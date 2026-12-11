//! The closed loop's state, stepped five minutes at a time
//! (`loop_world` says what a run is).  The whole state clones, so a run
//! can be forked at any step: the fork meets the same draws as the run.

use super::loop_credits::Credits;
use super::loop_gauge::Gauge;
use super::loop_kinds::{Desk, World};
use super::loop_plan::{Feed, Read, step as drive};
use super::loop_price::{self, Pricing};
use super::loop_rest::{refuse, rest};
use super::loop_serve::{renewals, serve};
use super::loop_world::{P, Policy, READ_ERR, RESTS, SHARE, STEP, WEEK, Week, accounts, hours, panes};
use super::oracle_tests::Rng;
use crate::quota::Quant;
use crate::sched::drive::{Planner, Watch};

/// Who drives each of the two weeks, and the moment counting starts:
/// `WEEK` counts the second week only, 0 both.
#[derive(Clone, Copy, Debug)]
pub(super) struct Weeks {
    pub drive: [Policy; 2],
    pub from: i64,
}

/// What runs beside the fleet: the attended pane, credits, the gauge.
#[derive(Clone)]
struct Side {
    desk: Option<Desk>,
    credits: Option<Credits>,
    gauge: Gauge,
}

/// A switch at a rest: when, which pane, from and to which account,
/// whether its reason was the week lapsing on its target
/// (`loop_rest::onto_lapse`), and, under the planner, the planning pass
/// whose output it was taken from, passes counted from 1; None under
/// today's rule, which plans nothing.
#[derive(Clone, Copy, Debug)]
pub(super) struct Moved {
    pub at: i64,
    pub k: usize,
    pub from: u8,
    pub to: u8,
    pub lapse: bool,
    pub pass: Option<u64>,
}

std::thread_local! {
    /// Diagnostic: mixed into the seed of the reading errors' stream, so
    /// one seed's week can be run again on other reading errors with the
    /// demand, the rests and the accounts as they were.  0 in every gate.
    pub(super) static READ_SALT: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

#[derive(Clone)]
pub(super) struct Loop {
    rng: Rng,
    noise: Rng,
    err: Vec<[f64; 2]>,
    hours: Vec<[f64; 2]>,
    pub acc: Vec<(Quant, i64)>,
    pub panes: Vec<P>,
    w: Week,
    planner: Planner,
    feed: Feed,
    side: Side,
    // the last moment demand went unmet; a renewal lapses as waste when
    // demand went unmet in the week before it
    last_unmet: Option<i64>,
    demand: [f64; 2],
    // the committed switches the planner last handed the executor
    watch: Vec<Watch>,
    // the planning passes run so far
    passes: u64,
    pub now: i64,
    weeks: Weeks,
    lim: super::Limits,
    pricing: Pricing,
    world: World,
    /// The switches at a rest, and every renewal: when, account, the
    /// week that lapsed there.
    pub moved: Vec<Moved>,
    pub renewed: Vec<(i64, u8, f64)>,
    /// The counted weeks as they stood at the run's end, once it has
    /// been stepped past it.
    ended: Option<Week>,
}

impl Loop {
    pub(super) fn new(seed: u64, weeks: Weeks, lim: super::Limits, pricing: Pricing, world: World) -> Loop {
        let mut rng = Rng(seed);
        let acc = accounts(&mut rng);
        let ctx = loop_price::starts(seed, 8, pricing);
        let steps = (2 * WEEK / STEP) as usize;
        Loop {
            rng,
            noise: Rng(seed ^ 0x5DEE_CE66_D1CE_4E5B ^ READ_SALT.get().wrapping_mul(0x9E37_79B9_7F4A_7C15)),
            err: vec![[0.0; 2]; 8],
            hours: hours(),
            acc,
            panes: panes(&ctx, world),
            w: Week::default(),
            planner: Planner::default(),
            feed: Feed::new(seed),
            side: Side { desk: world.attended.then(|| Desk::new(seed)), credits: world.credits.then(|| Credits::new(seed)), gauge: Gauge::new(steps) },
            last_unmet: None,
            demand: [0.0; 2],
            watch: Vec::new(),
            passes: 0,
            now: 0,
            weeks,
            lim,
            pricing,
            world,
            moved: Vec::new(),
            renewed: Vec::new(),
            ended: None,
        }
    }

    pub(super) fn gauge(&self) -> &Gauge {
        &self.side.gauge
    }

    /// The run's two weeks are over.
    pub(super) fn done(&self) -> bool {
        self.now >= 2 * WEEK
    }

    /// The counted weeks so far, measured; past the run's end, as they
    /// stood at the end.
    pub(super) fn week(&self) -> Week {
        if let Some(w) = self.ended {
            return w;
        }
        let mut w = self.w;
        self.side.gauge.finish(&mut w);
        w
    }

    /// Runs to the end and gives the counted weeks.
    pub(super) fn finish(&mut self) -> Week {
        while !self.done() {
            self.step();
        }
        self.week()
    }

    /// One five-minute step.  It may be stepped past the run's end: the
    /// second week's policy drives on and the switches and renewals are
    /// logged, but `week` stays at the end.
    pub(super) fn step(&mut self) {
        let now = self.now;
        if self.done() && self.ended.is_none() {
            self.ended = Some(self.week());
        }
        let (lim, pricing, world) = (self.lim, self.pricing, self.world);
        let policy = self.weeks.drive[usize::from(now >= WEEK)];
        if now == self.weeks.from {
            self.w = Week { double: self.w.double, short_stay: self.w.short_stay, ..Week::default() };
        }
        if now % 3600 == 0 {
            self.demand = self.hours[self.rng.below(self.hours.len())];
            if let Some(d) = &mut self.side.desk {
                let at = d.hour(&SHARE);
                for (k, p) in self.panes.iter_mut().enumerate() {
                    p.attended = at == Some(k);
                }
            }
        }
        for (q, renew) in &self.acc {
            if now >= *renew {
                self.renewed.push((now, q.id, q.r.max(0.0)));
            }
        }
        renewals(&mut self.acc, now, (self.last_unmet, self.weeks.from), &mut self.side.gauge, &mut self.w);
        self.side.gauge.watch(&self.acc);
        for e in &mut self.err {
            *e = [READ_ERR * (2.0 * self.noise.next() - 1.0), READ_ERR * (2.0 * self.noise.next() - 1.0)];
        }
        self.feed.step(&self.acc, &self.err, &self.panes, now, STEP);
        if let Some(v) = drive(&mut self.planner, (lim, pricing), policy, &Read { acc: &self.acc, err: &self.err, feed: &self.feed, now }, &self.panes, now, false) {
            self.watch = v;
            self.passes += 1;
        }
        let pass = matches!(policy, Policy::Planner { .. }).then_some(self.passes);
        for (k, rate) in RESTS.iter().enumerate().take(self.panes.len()) {
            if self.rng.next() < 1.0 - crate::detmath::exp(-rate / 12.0) {
                let from = self.panes[k].on;
                let read = Read { acc: &self.acc, err: &self.err, feed: &self.feed, now };
                if let Some(lapse) = rest(&read, &mut self.panes, k, now, policy, (&self.planner.standing, &self.watch, lim.dwell_h, pricing), &mut self.w) {
                    self.moved.push(Moved { at: now, k, from, to: self.panes[k].on, lapse, pass });
                }
            }
        }
        let (refused, short) = serve(&mut self.acc, &mut self.panes, [self.demand[0] * world.scale[0], self.demand[1] * world.scale[1]], now, pricing, &mut self.w);
        if short[0] + short[1] > 1e-12 {
            self.last_unmet = Some(now);
        }
        super::loop_diag::pending(now, &self.planner.standing);
        self.side.gauge.served(short);
        if let Some(c) = &mut self.side.credits {
            let (paid, unmet) = c.step(now, self.demand[1], STEP);
            self.w.credits += paid;
            self.w.credits_unmet += unmet;
        }
        for k in 0..self.panes.len() {
            if self.panes[k].stalled {
                refuse(&Read { acc: &self.acc, err: &self.err, feed: &self.feed, now }, &mut self.panes, k, now, pricing, &mut self.w);
            }
        }
        if refused && let Some(v) = drive(&mut self.planner, (lim, pricing), policy, &Read { acc: &self.acc, err: &self.err, feed: &self.feed, now }, &self.panes, now, true) {
            self.watch = v;
            self.passes += 1;
        }
        self.now += STEP;
    }
}
