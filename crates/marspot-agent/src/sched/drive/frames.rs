//! The planner driven over recorded inputs two ways: every few seconds,
//! as the shell's scan passes it, and only at the recorded events and the
//! moments `due` names.  Between two events the input moves only with the
//! clock: hours to a renewal, to a pane's earliest switch, to its going
//! back.  The two drivers search at the same moments, log the same lines
//! and watch the same switches when `due` names every moment at which a
//! pass would do more than re-time the standing plan.

use std::collections::HashMap;

use super::{Obs, Planner, Policy, Watch};
use crate::sched::level2::trigger::Why;
use crate::sched::level2::{Account, H2, Input, Limits, Pane, pass};

/// What one event handed the planner, owned.
#[derive(Clone, Debug)]
pub struct Frame {
    pub at: i64,
    pub accounts: Vec<Account>,
    pub panes: Vec<Pane>,
    pub young: [f64; 2],
    pub window_full: f64,
    pub pi: f64,
    pub fleet_left: usize,
    pub notices_left: usize,
    pub stale_feed: bool,
    pub limits: Limits,
    pub refused: bool,
    pub offers: u64,
    pub outside: Vec<u64>,
}

impl Frame {
    pub fn of(o: &Obs) -> Frame {
        let i = o.input;
        Frame { at: o.now, accounts: i.accounts.to_vec(), panes: i.panes.to_vec(), young: i.young, window_full: i.window_full, pi: i.pi, fleet_left: i.fleet_left, notices_left: i.notices_left, stale_feed: i.stale_feed, limits: i.limits, refused: o.refused, offers: o.offers, outside: o.outside.to_vec() }
    }

    /// The event's input as at `t`, only the clock moved.
    pub fn moved(&self, t: i64) -> (Vec<Account>, Vec<Pane>) {
        let dh = (t - self.at) as f64 / 3600.0;
        let mut accounts = self.accounts.clone();
        for a in &mut accounts {
            a.q.t = (a.q.t - dh).max(0.0);
            a.q.tf = (a.q.tf - dh).max(0.0);
        }
        let mut panes = self.panes.clone();
        for p in &mut panes {
            p.earliest_h = (p.earliest_h - dh).max(0.0);
            p.left = p.left.map(|(id, h)| (id, (h - dh).max(0.0)));
        }
        (accounts, panes)
    }
}

/// A pass that searched or logged: when, whether it searched, its lines.
pub type Said = (i64, bool, Vec<(&'static str, String)>);

#[derive(Default)]
pub struct Driven {
    pub planner: Planner,
    pub said: Vec<Said>,
    pub watched: HashMap<i64, Vec<Watch>>,
    /// The passes that searched because the standing structure stopped holding.
    pub unheld: Vec<i64>,
    /// Re-times on inputs only the clock moved since the pass before that
    /// cancelled a committed switch whose gain was gone.
    pub gain_gone: usize,
    /// Such passes at which an account's deadline came inside the horizon.
    pub entered: usize,
    /// The last pass's still inputs (`pass::still`) and deadlines.
    last: Option<(u64, Vec<f64>)>,
}

impl Driven {
    fn pass(&mut self, f: &Frame, t: i64) {
        let (accounts, panes) = f.moved(t);
        let input = Input { accounts: &accounts, panes: &panes, young: f.young, window_full: f.window_full, pi: f.pi, fleet_left: f.fleet_left, notices_left: f.notices_left, stale_feed: f.stale_feed, limits: f.limits };
        let obs = Obs { now: t, input: &input, refused: f.refused && t == f.at, offers: f.offers, outside: &f.outside, digest: None, today: None };
        // the pass as `Policy::step` runs it, with the reason it searched
        let ran = self.planner.pass(&obs);
        let mut log = Vec::new();
        let watch = self.planner.watch(&ran, &input, t, &mut log);
        Planner::ended_lines(&ran, &mut log);
        let still = pass::still(&input);
        if let (Some((s, d)), Some(r)) = (&self.last, &ran.done)
            && *s == still
        {
            self.gain_gone += usize::from(ran.due.is_none() && r.ended.cancelled.iter().any(|c| c.1 == "gain gone"));
            self.entered += usize::from(d.iter().zip(&r.plan.deadline).any(|(a, b)| *a >= H2 && *b < H2));
        }
        self.last = ran.done.as_ref().map(|r| (still, r.plan.deadline.clone()));
        if ran.due == Some(Why::Unheld) {
            self.unheld.push(t);
        }
        if ran.due.is_some() || !log.is_empty() {
            self.said.push((t, ran.due.is_some(), log));
        }
        self.watched.insert(t, watch);
    }
}

/// The frame in force at `t`: the last event at or before it.
fn frame_at(frames: &[Frame], t: i64) -> &Frame {
    let k = frames.partition_point(|f| f.at <= t);
    &frames[k - 1]
}

/// Passes every `tick` seconds from the first event to the last; every
/// event falls on a tick.
pub fn every(frames: &[Frame], tick: i64) -> Driven {
    let (start, end) = (frames[0].at, frames[frames.len() - 1].at);
    let mut d = Driven::default();
    for t in (start..=end).step_by(tick as usize) {
        d.pass(frame_at(frames, t), t);
    }
    d
}

/// Passes at the events and at the first tick on or after each moment
/// `due` names, as a driver passing every `tick` seconds would see it.
pub fn sparse(frames: &[Frame], tick: i64) -> Driven {
    let (start, end) = (frames[0].at, frames[frames.len() - 1].at);
    let mut d = Driven::default();
    d.planner.predict = true;
    let (mut t, mut k) = (start, 0);
    while t <= end {
        d.pass(frame_at(frames, t), t);
        while k < frames.len() && frames[k].at <= t {
            k += 1;
        }
        let due = d.planner.due().map(|x| start + (x - start + tick - 1).div_euclid(tick) * tick);
        t = frames.get(k).map(|f| f.at).into_iter().chain(due).min().unwrap_or(end + 1);
    }
    d
}

/// How the watch lists differ at each of `sparse`'s passes: in the
/// switches, in an exemption, by at most a second in a moment, in a gain.
pub fn watch_differs(every: &Driven, sparse: &Driven) -> [usize; 4] {
    let mut n = [0; 4];
    for (t, b) in &sparse.watched {
        let a = &every.watched[t];
        if a.iter().map(|w| (w.sid, w.from, w.to)).ne(b.iter().map(|w| (w.sid, w.from, w.to))) {
            n[0] += 1;
            continue;
        }
        for (x, y) in a.iter().zip(b) {
            let k = if x.w.exempt != y.w.exempt {
                1
            } else if (x.w.open_at, x.w.dead_at) != (y.w.open_at, y.w.dead_at) {
                assert!((x.w.open_at - y.w.open_at).abs() <= 1 && (x.w.dead_at - y.w.dead_at).abs() <= 1, "at {t}: {x:?} / {y:?}");
                2
            } else if (x.w.gain - y.w.gain).abs() >= 1e-9 {
                3
            } else {
                continue;
            };
            n[k] += 1;
        }
    }
    n
}

/// The first pass at which the two drivers' searches or lines differ.
pub fn first_said_difference(every: &Driven, sparse: &Driven) -> Option<usize> {
    let first = every.said.iter().zip(&sparse.said).position(|(a, b)| a != b);
    first.or_else(|| (every.said.len() != sparse.said.len()).then_some(every.said.len().min(sparse.said.len())))
}
