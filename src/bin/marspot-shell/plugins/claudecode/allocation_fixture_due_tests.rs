//! The planner as the made-up day drives it, passed every two seconds
//! as the shell's scan does and passed only at the day's scans, at the
//! moments `due` names and at the ticks the standing structure stopped
//! holding: both search at the same moments and log the same lines.
//!
//! The structure stops holding as the grid moves with the clock (a
//! keeper's latest moment leaving the horizon, a switch no longer in
//! time), at a tick no moment of `due` names; the pass that finds it
//! searches at once.  The shell passes every two seconds and finds it
//! within one; the sparse driver takes those ticks from the dense one.
//!
//! The day's scans (a minute apart) are the events.  Between two of
//! them the planner's input moves only with the clock: hours to a
//! renewal, to a pane's earliest switch, to its going back.  An account
//! reads as it last read, so the standing plan's switches move with the
//! clock as well, and each re-time rounds them again and carries the
//! last pass's gains: the switches watched depend on how often the plan
//! was re-timed.  At the sparse driver's passes the two watch lists
//! differ, by count, in the number of switches, in a switch's
//! exemption, by a second in a moment, and in a carried gain; those
//! counts are recorded.

use std::collections::HashMap;

use marspot_agent::sched::drive::{Obs, Planner, Policy, Watch};
use marspot_agent::sched::level2::trigger::Why;
use marspot_agent::sched::level2::{Account, Input, Limits, Pane};

/// The shell's scan interval, seconds.
const TICK_S: i64 = 2;
/// The watch lists' differences at the sparse driver's passes, recorded:
/// switches, exemption, a moment, a gain.  No pass differs in its
/// switches: a structure that stops holding is searched in the pass that
/// finds it, by both drivers at the same tick, so neither is left
/// watching nothing while the other watches a plan.
const WATCH_DIFFERS: [usize; 4] = [0, 1, 220, 0];

/// What one scan handed the planner, owned.
pub(super) struct Frame {
    at: i64,
    accounts: Vec<Account>,
    panes: Vec<Pane>,
    young: [f64; 2],
    window_full: f64,
    pi: f64,
    fleet_left: usize,
    notices_left: usize,
    stale_feed: bool,
    limits: Limits,
    refused: bool,
    offers: u64,
    outside: Vec<u64>,
}

impl Frame {
    pub(super) fn of(o: &Obs) -> Frame {
        let i = o.input;
        Frame { at: o.now, accounts: i.accounts.to_vec(), panes: i.panes.to_vec(), young: i.young, window_full: i.window_full, pi: i.pi, fleet_left: i.fleet_left, notices_left: i.notices_left, stale_feed: i.stale_feed, limits: i.limits, refused: o.refused, offers: o.offers, outside: o.outside.to_vec() }
    }

    /// The scan's input as at `t`, only the clock moved.
    fn moved(&self, t: i64) -> (Vec<Account>, Vec<Pane>) {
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
type Said = (i64, bool, Vec<(&'static str, String)>);

#[derive(Default)]
struct Driven {
    planner: Planner,
    said: Vec<Said>,
    watched: HashMap<i64, Vec<Watch>>,
    /// The passes that searched because the standing structure stopped holding.
    unheld: Vec<i64>,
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
        if ran.due == Some(Why::Unheld) {
            self.unheld.push(t);
        }
        if ran.due.is_some() || !log.is_empty() {
            self.said.push((t, ran.due.is_some(), log));
        }
        self.watched.insert(t, watch);
    }
}

/// The frame in force at `t`: the last scan at or before it.
fn frame_at(frames: &[Frame], t: i64) -> &Frame {
    let k = frames.partition_point(|f| f.at <= t);
    &frames[k - 1]
}

/// Passes at the scans, at the first tick on or after each moment `due`
/// names, as the shell would see it, and at the ticks in `unheld`.
fn sparse(frames: &[Frame], start: i64, end: i64, unheld: &[i64]) -> Driven {
    let mut d = Driven::default();
    let (mut t, mut k) = (start, 0);
    while t <= end {
        d.pass(frame_at(frames, t), t);
        while k < frames.len() && frames[k].at <= t {
            k += 1;
        }
        let due = d.planner.due().map(|x| start + (x - start + TICK_S - 1).div_euclid(TICK_S) * TICK_S);
        let held = unheld.iter().copied().find(|u| *u > t);
        t = frames.get(k).map(|f| f.at).into_iter().chain(due).chain(held).min().unwrap_or(end + 1);
    }
    d
}

/// How the watch lists differ at each of `sparse`'s passes.
fn watch_differs(every: &Driven, sparse: &Driven) -> [usize; 4] {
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

#[test]
fn allocation_fixture_day_passed_at_events_and_due_searches_and_logs_as_every_two_seconds() {
    let (_, frames) = super::fixture_tests::run_framed();
    let (start, end) = (frames[0].at, frames[frames.len() - 1].at);
    assert!(frames.iter().all(|f| (f.at - start) % TICK_S == 0), "the scans are on the tick");
    let mut every = Driven::default();
    for t in (start..=end).step_by(TICK_S as usize) {
        every.pass(frame_at(&frames, t), t);
    }
    let sparse = sparse(&frames, start, end, &every.unheld);
    let searched = |d: &Driven| d.said.iter().filter(|s| s.1).count();
    let differs = watch_differs(&every, &sparse);
    println!("every {TICK_S} s: {} passes, {} searches; at events and due: {} passes, {} searches; {} passes searched or logged, {} because the structure stopped holding; watch lists differ {differs:?}", every.watched.len(), searched(&every), sparse.watched.len(), searched(&sparse), sparse.said.len(), every.unheld.len());
    let first = every.said.iter().zip(&sparse.said).position(|(a, b)| a != b);
    assert!(first.is_none() && every.said.len() == sparse.said.len(), "first difference at {first:?}: every {:?} / sparse {:?}", first.map(|k| &every.said[k]), first.and_then(|k| sparse.said.get(k)));
    assert!(sparse.watched.len() * 4 < every.watched.len(), "due skips most ticks");
    assert_eq!(differs, WATCH_DIFFERS);
}
