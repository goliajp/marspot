//! The level-2 planner as a pass drives it.
//!
//! Each pass checks the pane speeds against what the accounts read
//! (`calibrate`, the factor in force scales the speeds the caller hands
//! in), then runs a full search or re-times the standing plan (`pass`):
//! as the live scheduler does, a full search when a trigger is due or
//! the standing structure no longer holds (`Cadence::Triggers`), or a
//! full search on the hour, after a refusal and on the first pass
//! (`Cadence::Hourly`, the closed loop's plain planner).  The switches
//! the executor watches and the committed switches a pass ended come
//! out as log lines and watches.

use crate::quota::Quant;
use crate::sched::calib::Calib;
use crate::sched::level2::exec::Deadlines;
use crate::sched::level2::pass::{self, Pass};
use crate::sched::level2::standing::{Ended, Standing};
use crate::sched::level2::trigger::{Now, Triggers, Why};
use crate::sched::level2::{Grid, Input, OrderScratch, Pane, gone};

use super::watch::{Watch, calib_line, digest, watches};
use super::{Actions, Obs, Policy};

/// The executor watches at most this many switches.
pub const WATCH_CAP: usize = 64;
/// The longest span a committed switch's gain is followed over, seconds.
const GONE_SPAN_S: i64 = 6 * 3600;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cadence {
    #[default]
    Triggers,
    Hourly,
}

#[derive(Clone, Debug, Default)]
pub struct Planner {
    pub cadence: Cadence,
    pub standing: Standing,
    triggers: Triggers,
    calib: Calib,
    /// The committed switches' deadlines the executor holds.
    pub deadlines: Deadlines,
    /// The last pass ended a committed switch.
    ended_last: bool,
    pub(super) planned_once: bool,
    /// The last pass, and what each account read at it, by id.
    pub(super) at: i64,
    read: Vec<(u8, f64)>,
    /// Each pass works out the moment the grid's order next changes, for
    /// `due`: a caller that passes only at events and at `due` sets it;
    /// the shell, scanning every two seconds, does not read `due`.
    pub predict: bool,
    /// With `predict`, the first moment after the last pass at which,
    /// with only the clock moving, the standing plan's holding could change
    /// or a committed switch's gain cross a bar it is held to.
    unheld_at: Option<i64>,
    order: OrderScratch,
    /// The executor's wait for a notice's answer, seconds.
    wait_s: i64,
}

/// One pass: why it searched, if it did, the standing plan's id before
/// it, and what it planned (`None`: the hourly planner had nothing to do).
pub struct Ran {
    pub due: Option<Why>,
    pub prev: u64,
    pub done: Option<Pass>,
}

impl Planner {
    /// Checks the speeds asked of each account (`asked`, by `quants`'
    /// order) against what the accounts read; the factor in force, and
    /// the `sched.calib` line when a window closes with a ratio or while
    /// a factor other than 1 is in force.
    pub fn calibrate(&mut self, now: i64, quants: &[Quant], asked: &[f64], stale_feed: bool) -> (f64, Option<String>) {
        let closed = self.calib.observe(now, quants, asked, stale_feed);
        let f = self.calib.factor();
        let line = (closed && (self.calib.closed.ratio.is_some() || f != 1.0)).then(|| calib_line(&self.calib.closed, f));
        (f, line)
    }

    /// The calibration, to hand to `restore_calib` in a later process.
    pub fn calib(&self) -> &Calib {
        &self.calib
    }

    /// Goes on from a calibration an earlier process kept.
    pub fn restore_calib(&mut self, c: Calib) {
        self.calib = c;
    }

    /// `Calib::accrue` on the planner's calibration.
    #[cfg(feature = "sim")]
    pub(crate) fn accrue(&mut self, now: i64, accounts: &[Quant], asked: &[f64]) -> bool {
        self.calib.accrue(now, accounts, asked)
    }

    /// A pass at `now` has something to do: always as the shell drives
    /// the planner; on the hour, after a refusal or the first time, hourly.
    pub fn wants(&self, now: i64, refused: bool) -> bool {
        self.cadence == Cadence::Triggers || refused || now % 3600 == 0 || !self.planned_once
    }

    /// One pass on `obs`.
    pub fn pass(&mut self, obs: &Obs) -> Ran {
        let (i, now) = (obs.input, obs.now);
        self.standing.inertia = Some(i.limits.inertia);
        self.at = now;
        self.read = i.accounts.iter().map(|x| (x.q.id, x.q.r)).collect();
        if self.cadence == Cadence::Hourly {
            return self.hourly(obs);
        }
        // the grid depends on the input alone: the pass and the order
        // change read the same one
        let g = Grid::new(i);
        let ran = self.run(obs, &g);
        self.unheld_at = if !self.predict {
            None
        // a plan that does not hold on the input it was passed on is searched
        // again by the next pass, whenever that comes
        } else if self.standing.schedules(i, &g, now).is_none() {
            Some(now + 1)
        } else {
            pass::order_change(&g, &self.standing, i, now, &mut self.order)
        };
        self.wait_s = i64::from(i.limits.notice_wait_min) * 60;
        if self.predict && self.unheld_at != Some(now + 1) {
            // a committed switch's gain moving with the clock alone, up to
            // the next moment anything else asks for a pass
            let until = self.due().unwrap_or(now + GONE_SPAN_S).min(now + GONE_SPAN_S);
            let gone = gone::crossing(&self.standing, i, now, until);
            self.unheld_at = self.unheld_at.into_iter().chain(gone).min();
        }
        ran
    }

    /// The executor made a committed switch: the next pass searches.
    pub fn switched(&mut self) {
        self.ended_last = true;
    }

    fn hourly(&mut self, obs: &Obs) -> Ran {
        let prev = self.standing.id;
        if !self.wants(obs.now, obs.refused) {
            return Ran { due: None, prev, done: None };
        }
        self.planned_once = true;
        let r = pass::full(&mut self.standing, obs.input, obs.digest.unwrap_or_else(|| digest(obs.input)), obs.now);
        Ran { due: Some(Why::First), prev, done: Some(r) }
    }

    fn run(&mut self, obs: &Obs, g: &Grid) -> Ran {
        let (i, now) = (obs.input, obs.now);
        let prev = self.standing.id;
        let d = || obs.digest.unwrap_or_else(|| digest(i));
        let quants: Vec<_> = i.accounts.iter().map(|x| x.q.clone()).collect();
        let high: Vec<f64> = i.accounts.iter().map(|x| i.panes.iter().filter(|p| p.on == x.q.id).map(|p| p.high[0] + p.high[1]).sum()).collect();
        let mut counted: Vec<u64> = i.panes.iter().map(|p| p.sid).collect();
        marspot_sort::all(&mut counted);
        let n = Now { at: now, accounts: &quants, high: &high, counted: &counted, offers: obs.offers, refused: obs.refused, ended: self.ended_last, outside: obs.outside };
        let mut due = self.triggers.due(&n);
        let mut before = Ended::default();
        if due.is_none() {
            match pass::retimed_on(g, &mut self.standing, i, now) {
                Ok(r) => {
                    self.ended_last = !r.ended.cancelled.is_empty() || !r.ended.missed.is_empty();
                    return Ran { due, prev, done: Some(r) };
                }
                // searched now: without a plan the executor watches nothing
                Err(ended) => (due, before) = (Some(Why::Unheld), ended),
            }
        }
        let mut r = pass::full_on(g, &mut self.standing, i, d(), now);
        self.triggers.searched(&n, &r.plan.empty.iter().map(|e| e[1]).collect::<Vec<_>>(), r.plan.cuts.get(1).copied().unwrap_or(1.0));
        before.cancelled.append(&mut r.ended.cancelled);
        before.missed.append(&mut r.ended.missed);
        r.ended = before;
        self.ended_last = !r.ended.cancelled.is_empty() || !r.ended.missed.is_empty();
        Ran { due, prev, done: Some(r) }
    }

    /// The switches the executor watches after `ran`; deadlines that
    /// passed are dropped.
    pub fn watch(&mut self, ran: &Ran, input: &Input, now: i64, log: &mut Vec<(&'static str, String)>) -> Vec<Watch> {
        match &ran.done {
            Some(r) => watches(&r.plan, input, &r.ended, now, WATCH_CAP, &mut self.deadlines, log),
            None => {
                self.deadlines.passed();
                Vec::new()
            }
        }
    }

    /// The committed switches `ran` cancelled or found missed.
    pub fn ended_lines(ran: &Ran, log: &mut Vec<(&'static str, String)>) {
        let Some(r) = &ran.done else { return };
        for (sid, why) in &r.ended.cancelled {
            log.push(("sched.plan.ended", format!("sid={sid} cancelled why={}", why.replace(' ', "_"))));
        }
        for sid in &r.ended.missed {
            log.push(("sched.plan.ended", format!("sid={sid} missed")));
        }
    }
}

/// Each pane's speeds scaled by the calibration factor `f`.
pub fn scale(panes: &mut [Pane], f: f64) {
    for p in panes {
        p.speed = p.speed.map(|x| x * f);
        p.high = p.high.map(|x| x * f);
        p.lost_work *= f;
    }
}

impl Policy for Planner {
    fn step(&mut self, obs: &Obs<'_>, out: &mut Actions) {
        let ran = self.pass(obs);
        out.searched = ran.due.is_some();
        out.watch = self.watch(&ran, obs.input, obs.now, &mut out.log);
        Self::ended_lines(&ran, &mut out.log);
    }

    /// The next moment a pass would do more than re-time the standing
    /// plan with nothing else changed: the pass right after one that
    /// ended a committed switch, a committed switch's window opening or
    /// closing, the moment the grid's order changes and the standing plan
    /// may stop holding (`pass::order_change`, only with `predict`) or a
    /// committed switch's gain may be gone (`gone::crossing`, likewise), a
    /// held deadline going stale, the triggers' own moments
    /// (`Triggers::wakes`); the next hour for the hourly planner.  A
    /// caller that sets `predict` and passes at events and at these
    /// moments searches at the same moments, logs the same lines and
    /// watches the same switches as one passing every few seconds.
    fn due(&self) -> Option<i64> {
        if self.cadence == Cadence::Hourly {
            return Some(self.at - self.at.rem_euclid(3600) + 3600);
        }
        if self.ended_last {
            return Some(self.at + 1);
        }
        // a deadline the last pass re-timed to its own moment is missed by the next
        let dead = self.standing.switches.iter().filter(|s| s.dead_at >= self.at).map(|s| s.dead_at.max(self.at + 1));
        let switches = self.standing.switches.iter().map(|s| s.open_at).chain(dead);
        let stale = self.deadlines.held().map(|d| d + self.wait_s + 1);
        switches.chain(stale).chain(self.unheld_at).chain(self.triggers.wakes(&self.read)).filter(|t| *t > self.at).min()
    }
}
