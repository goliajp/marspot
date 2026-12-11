//! The allocation core's view of one scan, for the choices the main
//! thread makes: where a refused pane goes, where a badge click sends
//! one, which account a pane leaving early goes to, and the resting
//! moves the scan worker decided.
//!
//! The worker builds it with the speeds it measured; where it has none
//! (no scan has carried one yet) the main thread builds the same view
//! from the scan with every pane at the default speed.  What the main
//! thread knows that the scan does not, an account that has refused a
//! pane since the feed was written, is laid over the accounts before
//! each choice, so a pane is not sent back to an account that just
//! refused it.

use marspot_term::id_hash::IdMap;

use super::allocation_inputs::{AccountIn, Snapshot};
use super::fable_need::FABLE;
use super::quota::helper_pick::{Placed, unread_pick};
use super::allocation_route::Caller;
use super::quota::{Move, Room};
use crate::plugins::allocation::choose::{HELPER_LAST_H, MUST_LAST_H, Mover, loads_split};
use crate::plugins::allocation::helper::{self, Placement, Scene, place_by};
use crate::plugins::allocation::notice::stranded;
use crate::plugins::allocation::replay::{Inputs, Kind, Rule, Why};
use crate::plugins::allocation::waste;
use crate::plugins::allocation::speed::default_rate;
use crate::plugins::allocation::{Class, EPS, KAPPA_FABLE, Quant};
use crate::host::published::Published;

/// Why a pane that has to move stays where it is.
pub(super) const ALL_OUT: &str = "every account is out";
pub(super) const NOWHERE: &str = "nowhere else to go";

/// The last sweep's view, for a helper started between sweeps.
static LAST: Published<View> = Published::new();

/// One pane in the plan: session, account, class, speed (weeks an
/// hour), and whether it is a helper.
pub(super) type PaneRow = (u64, u8, Class, f64, bool);

#[derive(Clone, Debug, PartialEq)]
pub(super) struct View {
    pub accounts: Vec<Quant>,
    pub b_f: f64,
    pub b_n: f64,
    pub panes: Vec<PaneRow>,
    /// The resting moves the core decided this scan, each with every
    /// input that decided it.
    pub rest: IdMap<u64, (u8, Why, Inputs)>,
    /// The rule the choices are made by, with what it read of the
    /// last day's resting moves.
    pub rule: Rule,
    /// Each pane's context where the scan read one, tokens.
    pub tokens: IdMap<u64, u64>,
    /// Each pane's restricted speed where the scan measured one; the
    /// rest of its speed is the other models'.
    pub fable: IdMap<u64, f64>,
    /// What other processes' leases hold on each account (account,
    /// restricted and other speed): load no choice here can move.
    pub fixed: Vec<(u8, f64, f64)>,
    /// Each pane's last change of account: the account it left, and when.
    pub left: IdMap<u64, (u8, i64)>,
    /// The moves off the wrong kind of room the pane plan valued, best first.
    pub spread: Vec<marspot_agent::sched::level2::value::Valued>,
}

impl View {
    /// The view of `snap` with each pane's restricted and plain speed
    /// from `rates`, in `snap.panes`' order, and `slope_f` the
    /// restricted use the accounts' readings show (weeks an hour).
    pub(super) fn from_rates(snap: &Snapshot, rates: &[(f64, f64)], slope_f: f64) -> View {
        let panes: Vec<PaneRow> = snap.panes.iter().zip(rates).map(|(p, (f, n))| (p.sid, p.profile, p.class, f + n, p.helper)).collect();
        let accounts = snap
            .accounts
            .iter()
            .map(|ac| ac.quant(snap.now, panes.iter().filter(|r| r.1 == ac.profile).map(|r| r.3).sum()))
            .collect();
        let (mut b_f, mut b_n) = marspot_agent::sched::drive::today::demand(rates, slope_f);
        let fixed = super::quota::helper_pick::leases::fixed_loads();
        b_f += fixed.iter().map(|x| x.1).sum::<f64>();
        b_n += fixed.iter().map(|x| x.2).sum::<f64>();
        let fable = snap.panes.iter().zip(rates).map(|(p, (f, _))| (p.sid, *f)).collect();
        View { accounts, b_f, b_n, panes, rest: IdMap::default(), rule: Rule::waste(0), tokens: IdMap::default(), fable, fixed, left: IdMap::default(), spread: Vec::new() }
    }

    /// The same with every pane at the default speed of its class.
    pub(super) fn of_defaults(snap: &Snapshot) -> View {
        let rates: Vec<(f64, f64)> = snap.panes.iter().map(|p| default_rate(p.class)).map(|(f, n, _)| (f, n)).collect();
        View::from_rates(snap, &rates, 0.0)
    }

    /// For a badge click between scans: the accounts as `accounts` read
    /// them now, the panes and their speeds as the last scan had them.
    pub(super) fn for_click(now: i64, accounts: Vec<AccountIn>, last: Option<&View>) -> View {
        let snap = Snapshot { now, accounts, ..Snapshot::default() };
        let mut v = View::of_defaults(&snap);
        if let Some(last) = last {
            let rate_on = |p: u8| last.panes.iter().filter(|r| r.1 == p).map(|r| r.3).sum();
            v.accounts = snap.accounts.iter().map(|ac| ac.quant(now, rate_on(ac.profile))).collect();
            v.panes = last.panes.clone();
            v.b_f = last.b_f;
            v.b_n = last.b_n;
            v.tokens = last.tokens.clone();
            v.fable = last.fable.clone();
            v.fixed = last.fixed.clone();
            v.left = last.left.clone();
        }
        v
    }

    /// Keep this view for the helpers started before the next sweep.
    pub(super) fn publish(&self) {
        LAST.publish(self.clone());
    }

    /// What a helper started now reads: the accounts as `accounts` read
    /// them and `rooms` judge them, the panes and their speeds as the
    /// last sweep had them.  Before any sweep has published a view no
    /// helper pane is known either way, so none is said to be shown.
    pub(super) fn helper_start_scene(now: i64, accounts: Vec<AccountIn>, rooms: &[(u8, Room)]) -> Scene {
        let last = LAST.get();
        let mut scene = View::for_click(now, accounts, last.as_deref()).helper_scene(rooms, None);
        if last.is_none() {
            scene.shown = None;
        }
        scene
    }

    /// What a helper's choice reads: the accounts as the main thread
    /// judges them and the speeds of every pane but `skip`.
    pub(super) fn helper_scene(&self, rooms: &[(u8, Room)], skip: Option<u64>) -> Scene {
        let accounts = self.judged(rooms);
        let loads = self.loads(&accounts, skip);
        Scene { accounts, loads, b_f: self.b_f, b_n: self.b_n, kappa: Some(KAPPA_FABLE), shown: Some(self.helpers()) }
    }

    /// The helper panes these loads hold: session, account, class.
    pub(super) fn helpers(&self) -> Vec<(u64, u8, Class)> {
        self.panes.iter().filter(|p| p.4).map(|p| (p.0, p.1, p.2)).collect()
    }

    /// Where a refused helper goes, rule (c), with the helpers `placed`
    /// whose panes these loads do not hold yet counted on their
    /// accounts; with the inputs that chose it when the core chose it.
    /// As for a pane, the core's target carries the helper with those
    /// there and placed there, for `HELPER_LAST_H`.  The fallback's
    /// accounts hold no reading for the helper's model, so none of them
    /// is held to that.
    pub(super) fn helper_must_move(&self, rooms: &[(u8, Room)], sid: u64, from: u8, class: Class, placed: &Placed) -> (Move, Option<Inputs>) {
        let mover = self.mover(sid, class);
        let scene = self.helper_scene(rooms, Some(sid));
        let counts = placed.counts();
        // the one objective holds no helper back
        let (named, inputs) = match place_by(&scene, mover, Some(from), &counts, self.rule) {
            Placement::To(to, inputs) => (Some(to), inputs),
            Placement::HeldBack(..) | Placement::Nowhere => (None, helper::inputs(&scene, mover, Some(from), &counts)),
        };
        let carries = |n: u8| carried_by(&inputs, n, HELPER_LAST_H);
        if let Some(to) = named {
            if carries(to) {
                return (Move::To(to), Some(inputs));
            }
            if let Some(to) = waste::pick(&inputs.accounts, &inputs.loads, mover, Some(from), inputs.kappa, HELPER_LAST_H, &self.rule.params(), |q| carries(q.id)) {
                return (Move::To(to), None);
            }
        }
        let model = (class == Class::Restricted).then_some(FABLE);
        match unread_pick(rooms, Some(from), model, placed) {
            Some(to) => (Move::To(to), None),
            None => (Move::Hold(ALL_OUT), None),
        }
    }

    /// Pane `sid` was sent to `to` this pass: the next choice counts it
    /// there.
    pub(super) fn placed(&mut self, sid: u64, to: u8) {
        if let Some(row) = self.panes.iter_mut().find(|p| p.0 == sid) {
            row.1 = to;
        }
    }

    /// The accounts as the main thread judges them: one it cannot speak
    /// for is left out, one refused shut, one refused Fable without it.
    pub(super) fn judged(&self, rooms: &[(u8, Room)]) -> Vec<Quant> {
        self.accounts
            .iter()
            .filter_map(|q| {
                let room = rooms.iter().find(|(p, _)| *p == q.id).map(|(_, r)| r)?;
                if *room == Room::Unknown {
                    return None;
                }
                let mut q = q.clone();
                q.open &= !room.refused_for(None);
                if room.refused_for(Some(FABLE)) {
                    q.f = 0.0;
                }
                Some(q)
            })
            .collect()
    }

    /// Each account's load from every pane but `skip`, by its two speeds.
    pub(super) fn loads(&self, accounts: &[Quant], skip: Option<u64>) -> Vec<crate::plugins::allocation::Load> {
        let split = |p: &PaneRow| {
            let a = self.fable.get(&p.0).copied().unwrap_or(if p.2 == Class::Restricted { p.3 } else { 0.0 }).min(p.3);
            (Some(p.1), a, p.3 - a)
        };
        let mut table: Vec<(Option<u8>, f64, f64)> = self.panes.iter().filter(|p| Some(p.0) != skip).map(split).collect();
        table.extend(self.fixed.iter().map(|(p, f, n)| (Some(*p), *f, *n)));
        loads_split(accounts, &table, None)
    }

    /// Pane `sid` judged as `class`, with its two speeds where measured.
    pub(super) fn mover(&self, sid: u64, class: Class) -> Mover {
        let known = self.panes.iter().any(|p| p.0 == sid);
        let fable = self.fable.get(&sid).copied().filter(|_| known);
        Mover { class, rate: self.rate_of(sid, class), tokens: self.tokens.get(&sid).copied(), fable }
    }

    fn rate_of(&self, sid: u64, class: Class) -> f64 {
        let (f, n, _) = default_rate(class);
        self.panes.iter().find(|p| p.0 == sid).map_or(f + n, |p| p.3)
    }

    /// What a choice for pane `sid` of `class` on `from` reads.
    fn inputs(&self, rooms: &[(u8, Room)], sid: u64, from: u8, class: Class, horizon_h: f64) -> Inputs {
        let accounts = self.judged(rooms);
        let loads = self.loads(&accounts, Some(sid));
        let mover = self.mover(sid, class);
        Inputs { accounts, b_f: self.b_f, b_n: self.b_n, kappa: Some(KAPPA_FABLE), loads, mover, here: from, kind: Kind::Out { horizon_h } }
    }

    /// Where a pane its account cannot answer goes, rule (a); with the
    /// inputs that chose it when the core chose it.  When no account
    /// read can take it, an account whose reading is missing for it
    /// is last before staying.
    ///
    /// A target is only one that carries the pane on top of every pane
    /// there and sent there this pass for `MUST_LAST_H` (`carried_by`).  The
    /// core ranks an account that would refuse within that horizon after
    /// one that would not, but still names it when nothing else is open,
    /// and a pass of refused panes then all land on an account at its
    /// last percent that refuses them within a minute (2026-12-10: eleven
    /// panes off P11, to P1, to P6, to P12 in three minutes).
    pub(super) fn must_move(&self, rooms: &[(u8, Room)], sid: u64, from: u8, class: Class) -> (Move, Option<Inputs>) {
        let inputs = self.inputs(rooms, sid, from, class, MUST_LAST_H);
        let plan = inputs.plan();
        if let Some((to, _)) = inputs.decide_by(&plan, self.rule) {
            if carried_by(&inputs, to, MUST_LAST_H) {
                return (Move::To(to), Some(inputs));
            }
            // the core's own inputs would replay to the account passed over
            let lasting = waste::pick(&inputs.accounts, &inputs.loads, inputs.mover, Some(from), inputs.kappa, MUST_LAST_H, &self.rule.params(), |q| carried_by(&inputs, q.id, MUST_LAST_H));
            if let Some(to) = lasting {
                return (Move::To(to), None);
            }
        }
        let others: Vec<Quant> = inputs.accounts.iter().filter(|q| q.id != from).cloned().collect();
        let why = if let Some(to) = unread_last(rooms, from, class) {
            return (Move::To(to), None);
        } else if others.is_empty() {
            NOWHERE
        } else if stranded(&others, class).is_some() {
            ALL_OUT
        } else {
            NOWHERE
        };
        (Move::Hold(why), None)
    }

    /// Where a badge click sends a pane: the account where it costs
    /// least, as for a pane that has to move; an account whose reading
    /// is missing last.  `model`: the model the pane is judged as.
    pub(super) fn by_hand(&self, rooms: &[(u8, Room)], sid: u64, from: u8, class: Class, model: Option<&str>) -> Option<(u8, Option<Inputs>)> {
        let inputs = self.inputs(rooms, sid, from, class, MUST_LAST_H);
        let picked = match waste::pick(&inputs.accounts, &inputs.loads, inputs.mover, Some(from), inputs.kappa, MUST_LAST_H, &self.rule.params(), |_| true) {
            Some(to) => Some((to, Some(inputs))),
            None => unread_last(rooms, from, class).map(|to| (to, None)),
        };
        match self.routed(rooms, "badge", sid, from, class, model, picked.as_ref().map(|p| p.0)) {
            Some(Move::To(to)) => Some((to, None)),
            _ => picked,
        }
    }

    /// Where the pane plan's routing table sends a pane leaving `from`
    /// (`kind` says why), logged next to today's choice `today`; `None`
    /// unless the table is live and its account has not refused the pane
    /// for `model`, the model it is judged as (its own cap counts for any
    /// model, not only Fable), and carries the pane with the panes there
    /// and sent there this pass for `MUST_LAST_H`, as today's choice must.
    pub(super) fn routed(&self, rooms: &[(u8, Room)], kind: &'static str, sid: u64, from: u8, class: Class, model: Option<&str>, today: Option<u8>) -> Option<Move> {
        let now = super::rooms::unix_now();
        let (line, live) = super::allocation_route::shadow_pane(kind, sid, class, self.rate_of(sid, class), Some(from), today, now);
        marspot::lx_info!("sched.route.shadow", &line);
        let dir = super::quota::helper_pick::events_dir();
        let by = Caller { dir: &dir, kind, sid, class, today, did: "move" };
        let fits = |t: u8| rooms.iter().any(|(n, r)| *n == t && !r.refused_for(model)) && carried_by(&self.inputs(rooms, sid, from, class, MUST_LAST_H), t, MUST_LAST_H);
        let to = live.used_if(fits, now, &by)?;
        Some(Move::To(to))
    }

    /// The cheapest of `allowed` for a pane leaving an account that runs
    /// short, with what chose it.
    pub(super) fn rank_among(&self, rooms: &[(u8, Room)], sid: u64, from: u8, class: Class, allowed: &[u8]) -> Option<(u8, Inputs)> {
        let inputs = self.inputs(rooms, sid, from, class, MUST_LAST_H);
        let to = waste::pick(&inputs.accounts, &inputs.loads, inputs.mover, Some(from), inputs.kappa, MUST_LAST_H, &self.rule.params(), |q| allowed.contains(&q.id))?;
        Some((to, inputs))
    }
}

/// Account `to` of `i` carries `i.mover` on top of its load for
/// `horizon_h`: run forward with the mover at its speeds, neither the
/// mover nor a class of the panes there that would be served that long
/// without it is refused sooner.  The forecast counts the renewals and
/// the five-hour window inside the horizon.  An account `i` holds no
/// reading of carries nothing.
fn carried_by(i: &Inputs, to: u8, horizon_h: f64) -> bool {
    let Some(k) = i.accounts.iter().position(|q| q.id == to) else { return false };
    let (q, load, m) = (&i.accounts[k], &i.loads[k], i.mover);
    let with = waste::forecast(q, load, Some((m, horizon_h)), i.kappa, horizon_h);
    let without = waste::forecast(q, load, None, i.kappa, horizon_h);
    let short = |o: &waste::Outcome, c: Class| o.out(c).is_some_and(|h| h < horizon_h);
    !short(&with, m.class) && [Class::Plain, Class::Restricted].into_iter().all(|c| load.of(c) <= EPS || short(&without, c) || !short(&with, c))
}

/// An account the feed covers but gives no reading of what bounds a
/// pane of `class` (its week, or for a Fable pane its Fable cap), and
/// that has not refused it: the core cannot weigh it, so it ranks after
/// every account it can, ahead of staying on one that is out.
fn unread_last(rooms: &[(u8, Room)], from: u8, class: Class) -> Option<u8> {
    let model = (class == Class::Restricted).then_some(FABLE);
    let unread: Vec<(u8, Room)> = rooms.iter().filter(|(p, r)| *p != from && *r != Room::Unknown && !r.known_for(model) && !r.refused_for(model)).cloned().collect();
    super::quota::best_profile(&unread, from, model)
}

/// The class a pane is judged as, from the model it is judged as.
pub(super) fn class_of_judged(model: Option<&str>) -> Class {
    if super::quota::needs_fable(model) { Class::Restricted } else { Class::Plain }
}

#[cfg(test)]
#[path = "allocation_view_tests.rs"]
mod tests;
