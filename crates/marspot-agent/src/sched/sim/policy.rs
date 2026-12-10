//! The policies under test, driven through `drive::Policy` exactly as
//! the shell drives them, and the executor that carries out what they
//! decide.
//!
//! Today's rule moves a resting pane at once and a refused pane where
//! `Out` says.  The planner hands the executor its watched switches: a
//! window open is noticed, and a minute later the switch is made if the
//! pass then still watches it, else it is off.  A pane refused under the
//! planner goes where today's rule's `Out` says, as in the shell.

use super::obs::{self, Seen};
use super::script::Script;
use super::state::{Ev, State};
use crate::quota::Quant;
use crate::quota::replay::Why;
use crate::sched::drive::clock;
use crate::sched::drive::notices::{holds, until};
use crate::sched::drive::today::Today;
use crate::sched::drive::{Actions, Cadence, Obs, Planner, Policy, Watch, planner};
use crate::sched::level2::exec::{self, At, NOTICE_S, Would};
use crate::sched::level2::{Input, Limits};

use super::desk::{self, Desks};
use super::engine::TICK_S;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Today,
    Planner,
    /// Today's rule and the moves the shell values (`value_moves`).
    Value,
    /// v5: today's rule only moves panes that are or soon will be
    /// refused; v5 picks where they go and makes every other resting
    /// move (`v5_targets`).
    V5,
    /// Panes stay where the record put them (`Config::moves`); no pass
    /// moves anything.
    Actual,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Today => "today",
            Kind::Planner => "planner",
            Kind::Value => "value",
            Kind::V5 => "v5",
            Kind::Actual => "actual",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        [Kind::Today, Kind::Planner, Kind::Value, Kind::V5, Kind::Actual].into_iter().find(|k| k.name() == s)
    }

    /// Today's rule moves resting panes.
    pub fn today_rule(self) -> bool {
        matches!(self, Kind::Today | Kind::Value | Kind::V5)
    }
}

/// One action the engine carries out: move pane (index) to an account
/// now, `why`; a notice to give.
pub enum Act {
    Move(usize, u8, Why),
    Notice(usize, u8),
}

pub struct Driver {
    pub kind: Kind,
    pub(super) today: Today,
    planner: Planner,
    pub limits: Limits,
    pub seen: Seen,
    watch: Vec<Watch>,
    /// What the policy logged, with when: the digest reads it.
    pub log: Vec<(i64, &'static str, String)>,
    pub passes: u64,
    pub searches: u64,
    /// Wall time spent in the policy's passes and calibration, seconds:
    /// a run's time less this is the simulator's own.
    pub spent: f64,
    /// Wall seconds by part: the forecast's hourly build, today's scene
    /// and step, the planner's input, its step, the replayed checks.
    pub split: [f64; 5],
    /// The calibration's last check, the readings it checked and the
    /// speeds asked of each account then.
    cal: Option<(i64, Vec<Quant>, Vec<f64>)>,
    /// The planned panes at the last pass: pane, account, speed asked.
    cal_panes: Vec<(u64, u8, f64)>,
    /// Whether the feed was stale at the last check `catch_up` made;
    /// `None` after a pass's own check.
    cal_stale: Option<bool>,
    /// Each pane's boundary rows, for today's rule's desk.
    desks: Desks,
    /// The last pass whose own actions moved a pane.
    moved_at: Option<i64>,
    /// Deciding beside the record without acting (`shadow`).
    pub(super) shadow: Option<super::shadow::Shadow>,
    mover: value_moves::Mover,
}

#[path = "value_moves.rs"]
mod value_moves;
#[path = "asked.rs"]
mod asked;
#[path = "v5_targets.rs"]
mod v5_targets;

impl Driver {
    /// `dense`: passed every two seconds, so `due` is never read.
    pub fn new(kind: Kind, limits: Limits, s: &Script, dense: bool) -> Driver {
        let mut seen = Seen::default();
        seen.origin = s.origin;
        let mut planner = Planner::default();
        planner.cadence = Cadence::Triggers;
        planner.predict = !dense;
        let desks = if kind.today_rule() { s.desks.clone() } else { Desks::default() };
        Driver { kind, today: Today::default(), desks, planner, limits, seen, watch: Vec::new(), log: Vec::new(), passes: 0, searches: 0, spent: 0.0, split: [0.0; 5], cal: None, cal_panes: Vec::new(), cal_stale: None, moved_at: None, shadow: None, mover: value_moves::Mover::new(s) }
    }

    /// The next moment a pass has to run though nothing happened: the
    /// policy's own, and for the planner the first moment one of its
    /// inputs flips with the clock alone (`drive::clock`), or the second
    /// after a pass whose actions moved a pane: the planner planned that
    /// pass on the panes before the move, and a standing switch of a pane
    /// today's rule moved off the account that refused it no longer holds
    /// at the shell's next scan.
    pub fn due(&self, st: &State, now: i64) -> Option<i64> {
        match self.kind {
            Kind::Today | Kind::Value | Kind::V5 => self.today.due().into_iter().chain(desk::next_change(st, &self.desks, now)).min(),
            Kind::Actual => None,
            Kind::Planner => {
                let panes = || obs::window_panes(st).map(|k| &st.panes[k]);
                let moves = panes().flat_map(|p| p.rest_moves.iter().chain(&p.planned).copied());
                let fleet = st.day_moves.iter().copied();
                let flip = clock::next_flip(now, moves, fleet, [], Some(self.seen.feed.at));
                let after_move = self.moved_at.filter(|&m| m >= now).map(|m| m + 1);
                self.planner.due().into_iter().chain(flip).chain(after_move).min()
            }
        }
    }

    /// The shell checks the speeds against the class plan's readings at
    /// every scan, two seconds apart, and sums the speeds asked over the
    /// time since the last check: the checks a run passed over since the
    /// last pass are made, on the readings and speeds that pass checked
    /// (nothing changes them between passes) and on whether the feed was
    /// stale then, before anything at `t` takes effect.
    pub fn catch_up(&mut self, t: i64) {
        let Some((last, quants, asked)) = self.cal.take() else { return };
        let t0 = std::time::Instant::now();
        let mut g = (last.div_euclid(TICK_S) + 1) * TICK_S;
        while g < t {
            // while the feed stays as stale as it was, a check only adds
            // to the window's ask
            let stale = self.seen.feed.stale(g);
            if self.cal_stale != Some(stale) || !self.planner.accrue(g, &quants, &asked) {
                if let (_, Some(l)) = self.planner.calibrate(g, &quants, &asked, stale) {
                    self.log.push((g, "sched.calib", l));
                }
                self.cal_stale = Some(stale);
            }
            g += TICK_S;
        }
        self.cal = Some((last.max(g - TICK_S), quants, asked));
        self.spent += t0.elapsed().as_secs_f64();
        self.split[4] += t0.elapsed().as_secs_f64();
    }

    /// Panes were moved after the last pass worked out the speeds asked of
    /// each account: the checks until the next pass ask them of the
    /// accounts the panes are on now, as the shell's next scan would.
    pub fn moved(&mut self, st: &State, now: i64) {
        self.moved_at = Some(now);
        let Some((_, quants, asked)) = self.cal.as_mut() else { return };
        for p in self.cal_panes.iter_mut() {
            if let Some(k) = st.ix(p.0) {
                p.1 = st.panes[k].on;
            }
        }
        *asked = asked_of(quants, &self.cal_panes);
        self.cal_stale = None;
    }

    /// One pass at `now`: what the policy decides, not yet carried out.
    pub fn pass(&mut self, st: &mut State, now: i64, rewrite: impl Fn(usize) -> f64) -> Vec<Act> {
        let t0 = std::time::Instant::now();
        let acts = self.decide(st, now, rewrite);
        self.spent += t0.elapsed().as_secs_f64();
        acts
    }

    fn decide(&mut self, st: &mut State, now: i64, rewrite: impl Fn(usize) -> f64) -> Vec<Act> {
        self.passes += 1;
        let refused = !st.refused.is_empty();
        for (sid, at) in st.refused.drain(..) {
            self.log.push((at, "sim.refused", format!("sid={sid}")));
        }
        let mut acts = Vec::new();
        if self.kind == Kind::Actual {
            self.asked(st, now, &rewrite);
            return acts;
        }
        let ix = |st: &State, sid: u64| st.ix(sid);
        // under the planner today's rule only places refused panes: with
        // none, its pass moves nothing
        let out = obs::window_panes(st).any(|k| st.panes[k].blocked);
        if self.kind == Kind::Planner && !out {
            self.plan(st, now, refused, &rewrite, &mut acts);
            return acts;
        }
        let t0 = std::time::Instant::now();
        if let Some(sh) = &self.shadow {
            sh.refresh(st, now);
        }
        let mut scene = obs::scene(st, &self.seen.feed, now, self.kind.today_rule(), self.seen.slope_f());
        if self.kind.today_rule() {
            scene.desk = Some(desk::desk(st, &self.desks, &self.seen, now));
        }
        let dummy = Input { accounts: &[], panes: &[], young: [0.0; 2], window_full: 0.0, pi: 0.0, fleet_left: 0, notices_left: 0, stale_feed: false, limits: self.limits };
        let o = Obs { now, input: &dummy, refused, offers: 0, outside: &[], digest: None, today: Some(&scene) };
        let mut out = Actions::default();
        if self.shadow.is_some() {
            self.shadow_step(&o, now);
            return acts;
        }
        match self.kind {
            Kind::Today | Kind::Value | Kind::V5 => self.today.step(&o, &mut out),
            // a refused pane goes where today's rule's `Out` says; nothing rests in this scene
            Kind::Planner | Kind::Actual => Today::default().step(&o, &mut out),
        }
        if self.kind == Kind::V5 {
            self.v5_targets(st, now, &rewrite, &mut out.moves);
        }
        for (sid, to, why) in out.moves.drain(..) {
            self.log.push((now, "sim.move", format!("sid={sid} to={to} why={}", why.word())));
            acts.extend(ix(st, sid).map(|k| Act::Move(k, to, why)));
        }
        self.split[1] += t0.elapsed().as_secs_f64();
        if self.kind == Kind::Planner {
            self.plan(st, now, refused, &rewrite, &mut acts);
        }
        if matches!(self.kind, Kind::Value | Kind::V5) {
            self.value_moves(st, now, &rewrite, &mut acts);
        }
        acts
    }

    fn plan(&mut self, st: &State, now: i64, refused: bool, rewrite: &impl Fn(usize) -> f64, acts: &mut Vec<Act>) {
        let t0 = std::time::Instant::now();
        let Some(mut b) = obs::built(st, &mut self.seen, now, &self.limits, &self.planner.standing, rewrite) else { return };
        let t1 = std::time::Instant::now();
        self.split[2] += (t1 - t0).as_secs_f64();
        let quants: Vec<_> = b.accounts.iter().map(|x| x.q.clone()).collect();
        self.cal_panes = b.panes.iter().map(|p| (p.sid, p.on, p.speed[0] + p.speed[1])).collect();
        let asked = asked_of(&quants, &self.cal_panes);
        let (f, line) = self.planner.calibrate(now, &quants, &asked, b.stale_feed);
        if let Some(l) = line {
            self.log.push((now, "sched.calib", l));
        }
        planner::scale(&mut b.panes, f);
        self.cal = Some((now, quants, asked));
        self.cal_stale = None;
        let input = obs::input(&b, self.limits);
        let told = st.panes.iter().filter_map(|p| p.notice.map(|(to, at, _)| (p.sid, to, until(at))));
        self.planner.hold(&holds(told, &self.watch, now));
        let o = Obs { now, input: &input, refused, offers: 0, outside: &b.outside, digest: None, today: None };
        let mut out = Actions::default();
        self.planner.step(&o, &mut out);
        self.split[3] += t1.elapsed().as_secs_f64();
        self.searches += u64::from(out.searched);
        if out.searched {
            let n = self.planner.standing.switches.len();
            self.log.push((now, "sim.plan", format!("standing={n} watch={}", out.watch.len())));
        }
        self.log.extend(out.log.into_iter().map(|(t, l)| (now, t, l)));
        self.watch = out.watch;
        for w in &self.watch {
            let Some(k) = st.ix(w.sid) else { continue };
            let p = &st.panes[k];
            if p.notice.is_some() || p.on != w.from || p.blocked {
                continue;
            }
            if exec::decide(&w.w, &At { at: now, typed_at: None }) == Would::Notify {
                acts.push(Act::Notice(k, w.to));
            }
        }
    }

    /// Today's rule's moves before the run, as its limits count them.
    pub fn seed_today(&mut self, day: &[i64], band: &[i64]) {
        self.today.day = day.to_vec();
        self.today.band = band.to_vec();
    }
}

/// The speed asked of each account, by `quants`' order.
fn asked_of(quants: &[Quant], panes: &[(u64, u8, f64)]) -> Vec<f64> {
    quants.iter().map(|q| panes.iter().filter(|p| p.1 == q.id).map(|p| p.2).sum::<f64>()).collect()
}

/// The notice for pane `k` to `to`, told at `now`.
pub fn notice(st: &mut State, k: usize, to: u8, now: i64) {
    st.notice_gen += 1;
    st.panes[k].notice = Some((to, now, st.notice_gen));
    st.q.push(now + NOTICE_S, Ev::Notice(k, st.notice_gen));
}
