//! Today's rule as a pass drives it: the scene one scan's decisions
//! read (the accounts, the fleet's two speeds, the class plan, where
//! each pane is), what the decision about each pane reads (`Inputs`),
//! and the decision itself under the waste rule.  The live scheduler
//! walks the panes through `Scene::decide` with its own bookkeeping
//! between them; `Today` is the same walk as a `Policy`, its moves
//! counted the way the live budget counts them.

use crate::quota::choose::{HELPER_LAST_H, MUST_LAST_H, Mover, loads_split};
use crate::quota::plan::{Plan, plan};
use crate::quota::replay::{Inputs, Kind, Rule, Why};
use crate::quota::rest::{BAND_COOLDOWN_H, NO_RETURN_H, RESTRICTED_USER, is_keeper};
use crate::quota::lapse::TURN_GAP_H;
use crate::quota::{Class, KAPPA_FABLE, Load, Quant};

use super::{Actions, Obs, Policy};

const WEEK_S: i64 = 7 * 24 * 3600;
const DAY_S: i64 = 24 * 3600;
const HOUR_S: i64 = 3600;

/// One pane as today's rule reads it.
#[derive(Clone, Debug, PartialEq)]
pub struct Pane {
    pub sid: u64,
    /// The account it is bound to.
    pub profile: u8,
    /// Where it may sit (`class_of`).
    pub class: Class,
    /// Restricted and plain speed, weeks an hour, and whether they were
    /// measured.
    pub f: f64,
    pub n: f64,
    pub known: bool,
    /// Its context, as its transcript's last reply read says.
    pub tokens: Option<u64>,
    /// Its account cannot answer it now.
    pub out: bool,
    pub helper: bool,
    pub resting: bool,
    /// Marked as needing Fable now, or the mark ended under a day ago.
    pub marked: bool,
    /// When it was last bound, the account it left and when, and its
    /// resting moves, unix seconds.
    pub bound_at: Option<i64>,
    pub left: Option<(u8, i64)>,
    pub rest_moves: Vec<i64>,
    /// In a turn: since when it has written no turn end, unix seconds;
    /// `None` resting or not known.
    pub busy_since: Option<i64>,
    /// Its last move onto lapsing week was to an account that renews at
    /// this moment: no other such move before it.
    pub lapse_until: Option<i64>,
}

impl Pane {
    pub fn rate(&self) -> f64 {
        self.f + self.n
    }
}

/// Where a pane reported as `class` may sit: restricted when it runs
/// Fable or its own measured use of Fable (`f`) says it uses it.
pub fn class_of(class: Class, f: f64) -> Class {
    if class == Class::Restricted || f > RESTRICTED_USER { Class::Restricted } else { Class::Plain }
}

/// The fleet's two speeds from each pane's `(restricted, plain)` speed:
/// every pane's restricted use, a plain pane's agents' too; the
/// readings (`slope_f`) also see what nothing here measured.
pub fn demand(rates: &[(f64, f64)], slope_f: f64) -> (f64, f64) {
    let b_f = rates.iter().map(|(f, _)| f).sum::<f64>().max(slope_f);
    let b_n = rates.iter().map(|(_, n)| n).sum();
    (b_f, b_n)
}

/// Everything one scan's decisions read.
#[derive(Clone, Debug)]
pub struct Scene {
    pub now: i64,
    pub accounts: Vec<Quant>,
    pub b_f: f64,
    pub b_n: f64,
    pub plan: Plan,
    /// Per pane: where this scan has it, its class, its speed; a resting
    /// move decided earlier in the scan moves it here.
    pub table: Vec<(Option<u8>, Class, f64)>,
    pub panes: Vec<Pane>,
    pub stale_feed: bool,
    /// Moves inside the band limit's last hour.
    pub band_last_hour: usize,
    /// What the main thread reads to carry the decisions out; `None`:
    /// every decision is carried out.
    pub desk: Option<super::sweep::Desk>,
    /// How much of the week a full Fable window is worth, as the
    /// decisions read it.
    pub kappa: f64,
    /// Load no decision here can move, by account: restricted and other
    /// speeds (weeks an hour), the sessions other processes hold there.
    pub fixed: Vec<(u8, f64, f64)>,
}

/// One pane's decision: what it read, the rule it was made by, where it goes.
pub struct Decided {
    pub inputs: Option<Inputs>,
    pub rule: Rule,
    pub to: Option<(u8, Why)>,
}

impl Scene {
    pub fn new(now: i64, accounts: Vec<Quant>, (b_f, b_n): (f64, f64), panes: Vec<Pane>, stale_feed: bool, band_last_hour: usize) -> Scene {
        let plan = plan(&accounts, b_f, b_n, Some(KAPPA_FABLE));
        let table = panes.iter().map(|x| (Some(x.profile), x.class, x.rate())).collect();
        Scene { now, accounts, b_f, b_n, plan, table, panes, stale_feed, band_last_hour, desk: None, kappa: KAPPA_FABLE, fixed: Vec::new() }
    }

    /// The scene with a Fable window worth `kappa` of a week: what a
    /// shell built with another value read.
    pub fn with_kappa(mut self, kappa: f64) -> Scene {
        self.plan = plan(&self.accounts, self.b_f, self.b_n, Some(kappa));
        self.kappa = kappa;
        self
    }

    /// The same with `fixed` on the accounts besides the panes; the
    /// demand handed to `new` already holds it.
    pub fn with_fixed(mut self, fixed: Vec<(u8, f64, f64)>) -> Scene {
        self.fixed = fixed;
        self
    }

    /// Each account's load by the panes' two speeds, where this scan has
    /// each pane, leaving out the pane at `skip`; the fixed load after.
    pub fn loads(&self, skip: Option<usize>) -> Vec<Load> {
        let mut split: Vec<(Option<u8>, f64, f64)> = self.panes.iter().zip(&self.table).map(|(x, t)| (t.0, x.f, x.n)).collect();
        split.extend(self.fixed.iter().map(|(p, f, n)| (Some(*p), *f, *n)));
        loads_split(&self.accounts, &split, skip)
    }

    /// What the decision about pane `i` reads, or `None` when there is
    /// none to make (busy and able to work).
    pub fn inputs(&self, i: usize) -> Option<Inputs> {
        let x = &self.panes[i];
        let mover = Mover { class: x.class, rate: x.rate(), tokens: x.tokens, fable: Some(x.f) };
        // where the pane is as this scan has it: a resting move decided for
        // it earlier in the scan does not come back to it
        let here = self.table[i].0.unwrap_or(x.profile);
        let base = |loads, kind| Inputs { accounts: self.accounts.clone(), b_f: self.b_f, b_n: self.b_n, kappa: Some(self.kappa), loads, mover, here, kind };
        if x.out {
            let horizon_h = if x.helper { HELPER_LAST_H } else { MUST_LAST_H };
            return Some(base(self.loads(Some(i)), Kind::Out { horizon_h }));
        }
        let hours = |at: i64| (self.now - at) as f64 / 3600.0;
        let left: Vec<(u8, f64)> = x.left.map(|(id, at)| (id, hours(at))).into_iter().collect();
        let moves_week = x.rest_moves.iter().filter(|at| self.now - **at < WEEK_S).count();
        let keeps_restricted = x.marked || x.f > RESTRICTED_USER;
        if !x.resting {
            // a turn shorter than the gap is let run: it ends soon and the
            // pane is judged at its boundary
            let since_boundary_h = x.busy_since.map(hours).filter(|h| *h >= TURN_GAP_H)?;
            let kind = Kind::Busy { since_boundary_h, since_move_h: x.bound_at.map(hours), left, band_last_hour: self.band_last_hour, stale_feed: self.stale_feed, keeps_restricted, moves_week };
            return Some(base(self.loads(None), kind));
        }
        // the pane that stays when an account runs low is the slowest of its
        // class there, counting the moves decided earlier in this scan
        let same = self.panes.iter().zip(&self.table).filter(|(y, t)| y.sid != x.sid && t.0 == Some(here) && y.class == x.class).map(|(y, _)| (y.sid, y.rate()));
        let kind = Kind::Rest {
            keeper: is_keeper((x.sid, x.rate()), same),
            since_move_h: x.bound_at.map(hours),
            left,
            band_last_hour: self.band_last_hour,
            demand: self.b_f + self.b_n,
            stale_feed: self.stale_feed,
            speed_known: x.known,
            keeps_restricted,
            moves_week,
        };
        Some(base(self.loads(None), kind))
    }

    /// Where a pane not yet on any account goes: the order of a pane that
    /// has to move, from nowhere (`Kind::New`), with the must-move horizon,
    /// under the waste rule; `None` when no account takes it.
    pub fn place_new(&self, mover: Mover, moves_day: usize) -> Option<u8> {
        let inputs = Inputs { accounts: self.accounts.clone(), b_f: self.b_f, b_n: self.b_n, kappa: Some(self.kappa), loads: self.loads(None), mover, here: 0, kind: Kind::New { horizon_h: MUST_LAST_H } };
        inputs.decide_by(&self.plan, Rule::waste(moves_day)).map(|x| x.0)
    }

    /// The order the panes are decided in: those resting or refused,
    /// then those in a turn, so a move at a turn boundary is weighed
    /// before one that interrupts a turn and the latter sees it.
    pub fn order(&self) -> Vec<usize> {
        let (first, then): (Vec<usize>, Vec<usize>) = (0..self.panes.len()).partition(|&i| self.panes[i].resting || self.panes[i].out);
        first.into_iter().chain(then).collect()
    }

    /// The decision about pane `i` with `moves_day` resting moves already
    /// counted today; a resting move is where the panes judged after it
    /// see it.
    pub fn decide(&mut self, i: usize, moves_day: usize) -> Decided {
        let inputs = self.inputs(i);
        let rule = Rule::waste(moves_day);
        // one move onto lapsing week a pane until the account it went to renews
        let again = self.panes[i].lapse_until.is_some_and(|u| self.now < u);
        let to = inputs.as_ref().and_then(|x| x.decide_by(&self.plan, rule)).filter(|(_, why)| !(why.lapse() && again));
        if let Some((t, why)) = to
            && inputs.is_some()
            && why.resting()
        {
            self.table[i].0 = Some(t);
        }
        Decided { inputs, rule, to }
    }
}

/// Today's rule as a policy: each pass walks the scene handed in
/// (`Obs::today`), decides each pane, and moves the panes the main
/// thread would move (`sweep`, when the scene carries a desk); moves
/// count against the day and the band limit as the live ones do.  A
/// move counts when it is carried out; a decision the desk holds back
/// counts nothing, as the shell counts only the switches it hands over.
#[derive(Clone, Debug, Default)]
pub struct Today {
    /// Moves of the last day, and the band-limited moves of the last
    /// hour, unix seconds.
    pub day: Vec<i64>,
    pub band: Vec<i64>,
    /// The next moment a limit the last pass met runs out.
    next: Option<i64>,
    /// Keep each pane's decision of the next pass in `decided`.
    pub keep: bool,
    /// The last pass's decision of each pane, when `keep`: pane, what it
    /// read, the rule, where it goes.
    pub decided: Vec<(u64, Option<crate::quota::replay::Inputs>, Rule, Option<(u8, Why)>)>,
}

impl Today {
    /// The moves the policy counts that are older than its windows are
    /// forgotten as of `now`.
    pub fn age(&mut self, now: i64) {
        self.day.retain(|t| now - t < DAY_S);
        self.band.retain(|t| now - t < HOUR_S);
    }

    fn limits_end(&self, s: &Scene, now: i64) -> Option<i64> {
        let cool = (BAND_COOLDOWN_H * 3600.0) as i64;
        let back = (NO_RETURN_H * 3600.0) as i64;
        let panes = s.panes.iter().filter(|x| !x.out).flat_map(|x| {
            let week = x.rest_moves.iter().filter(|at| now - **at < WEEK_S).map(|at| at + WEEK_S);
            x.bound_at.map(|t| t + cool).into_iter().chain(x.left.map(|l| l.1 + back)).chain(week)
        });
        // a turn reaching the gap, a pane free to move onto lapsing week again
        let busy = s.panes.iter().filter(|x| !x.resting && !x.out).filter_map(|x| x.busy_since.map(|b| b + (TURN_GAP_H * 3600.0) as i64));
        let lapse = s.panes.iter().filter_map(|x| x.lapse_until);
        let panes = panes.chain(busy).chain(lapse);
        let counts = self.day.iter().map(|t| t + DAY_S).chain(self.band.iter().map(|t| t + HOUR_S));
        let desk = s.desk.iter().flat_map(|d| d.panes.iter()).flat_map(|p| {
            let left = |d: std::time::Duration, of: std::time::Duration| (d < of).then(|| now + (of - d).as_secs() as i64);
            [left(p.facts.idle_for, super::gate::SETTLE), p.facts.since_last.and_then(|x| left(x, super::gate::COOLDOWN))]
        });
        panes.chain(counts).chain(desk.flatten()).filter(|t| *t > now).min()
    }

    /// A move made at `now` counted against the limits it falls under.
    fn made(&mut self, why: Why, now: i64) {
        if matches!(why, Why::Plan | Why::Rescue | Why::UOut) || why.by_waste() {
            self.band.push(now);
        }
        if super::clock::counts_today(why.word()) {
            self.day.push(now);
        }
    }
}

impl Policy for Today {
    fn step(&mut self, obs: &Obs<'_>, out: &mut Actions) {
        let Some(scene) = obs.today else { return };
        self.age(obs.now);
        let mut s = scene.clone();
        let mut decided = vec![None; s.panes.len()];
        for i in s.order() {
            s.band_last_hour = self.band.len();
            let d = s.decide(i, self.day.len());
            if self.keep {
                self.decided.push((s.panes[i].sid, d.inputs, d.rule, d.to));
            }
            decided[i] = d.to;
        }
        let moves = match &scene.desk {
            Some(desk) => {
                // no timed switch is made beside today's rule here: one cap
                let cap = crate::quota::waste::PARAMS.per_day;
                super::sweep::carry_out(scene, &decided, desk, super::day::DayLeft::at(cap, cap, self.day.len()))
            }
            None => s.panes.iter().zip(&decided).filter_map(|(x, d)| d.map(|(to, why)| (x.sid, to, why))).collect(),
        };
        // a move held back for one this pass made (one at a turn boundary
        // before one that ends work) is weighed again at the next scan
        let again = (!moves.is_empty()).then_some(obs.now + 1);
        for (sid, to, why) in moves {
            self.made(why, obs.now);
            out.moves.push((sid, to, why));
        }
        self.next = self.limits_end(&s, obs.now).into_iter().chain(again).min();
    }

    /// Between passes nothing today's rule reads moves but the clock: a
    /// pane's cooldown after a move, its ban on going back, the moves
    /// counted in the day, the hour and the week, and a pane settling or
    /// cooling down at the desk run out at known moments.
    fn due(&self) -> Option<i64> {
        self.next
    }
}
