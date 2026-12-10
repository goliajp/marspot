//! What the planner policy of the closed loop reads and hands a full
//! search: the accounts as read, level 1's spare and prices from the
//! recorded restricted buckets, and each pane's level (its measured
//! speed times the forecast's bias) and three-hour speed (its measured
//! speed times its own factor).
//!
//! The loop's measured speed has a three-hour half-life: it stands for
//! the shell's three-hour speed, and the 24-hour level is the forecast
//! made wrong by `bias`.  The three-hour speed is given the error the
//! rule it is compared with reads: true (`short` 1) against today's rule
//! on the true speeds, wrong by the same factor (`short` = `bias`)
//! against today's rule on the same wrong speeds, so the two sides see
//! the same information.  Panes whose three-hour speed is outside the
//! band around their level are handed to the triggers as the shell
//! hands them; no offers are modelled.  As in the shell, the speeds are
//! checked against what the accounts read (`calib`) and scaled by the
//! factor in force.  The planner is driven by the scheduler's own
//! driver (`drive`), the one the shell drives it by.  The feed goes out
//! now and then, and the accounts are read then as the shell reads them
//! (`Feed`).

use super::loop_world::{P, Policy, RESTS, WEEK, hours, speeds};
use super::tests::KAPPA;
use super::*;
use crate::quota::Quant;
use crate::sched::drive::{self, Actions, Cadence, Obs, Planner, Watch};
use crate::sched::drive::frames::Frame;
use crate::sched::level1::{self, World};

std::thread_local! {
    /// While `Some`, every reading's input as the planner was handed it.
    pub(super) static FRAMES: std::cell::RefCell<Option<Vec<Frame>>> = const { std::cell::RefCell::new(None) };
}

/// What the policies read of the accounts: each one's week and
/// restricted window, with this reading's error, or while the feed is
/// out, as the shell reads them then (`Feed`).
pub(super) struct Read<'a> {
    pub acc: &'a [(Quant, i64)],
    pub err: &'a [[f64; 2]],
    pub feed: &'a Feed,
    pub now: i64,
}

impl Read<'_> {
    pub(super) fn quants(&self) -> Vec<Quant> {
        if self.feed.out(self.now) {
            return self.feed.stale(self.now);
        }
        self.fresh()
    }

    /// Each account's week renewal has passed since the reading the
    /// policies read: only while the feed is out.  A fresh reading taken
    /// at a renewal is the renewed account's.
    pub(super) fn renewed(&self) -> Vec<bool> {
        if self.feed.out(self.now) {
            return self.feed.renewed(self.now);
        }
        vec![false; self.acc.len()]
    }

    fn fresh(&self) -> Vec<Quant> {
        fresh(self.acc, self.err)
    }

    /// The feed is older than the shell's stale-feed limit.
    pub(super) fn stale_feed(&self) -> bool {
        self.feed.out(self.now) && self.now - self.feed.since > STALE_FEED_S
    }
}

fn fresh(acc: &[(Quant, i64)], err: &[[f64; 2]]) -> Vec<Quant> {
    acc.iter()
        .zip(err)
        .map(|((q, _), e)| {
            // an account that refuses reads empty: the feed knows it
            let read = |x: f64, e: f64, top: f64| if x <= 0.0 { 0.0 } else { (x + e).clamp(0.0, top) };
            let r = read(q.r, e[0], 1.0);
            Quant { r, f: read(q.f.min(q.r), e[1], r), ..q.clone() }
        })
        .collect()
}

/// The shell's limits: a feed older than this is stale, and an account
/// reading older than this has its week pushed forward by the measured
/// speeds of the panes on it.
const STALE_FEED_S: i64 = 15 * 60;
const STALE_ACCOUNT_S: i64 = 30 * 60;
/// Feed outages: how often one starts, an hour, and how long one lasts,
/// seconds.  Two days of recorded decisions read no stale
/// account in 776 readings over 34 hours, which bounds the share of time
/// with the feed out to a few percent: one outage in about four days,
/// lasting from a reading missed to three hours (the length is not in
/// the records).
const OUT_PER_H: f64 = 0.01;
const OUT_S: [f64; 2] = [20.0 * 60.0, 180.0 * 60.0];

/// The usage feed as the shell sees it, outages drawn from a stream of
/// their own so that both policies meet the same ones.
pub(super) struct Feed {
    rng: super::oracle_tests::Rng,
    /// The last fresh reading, and when it was read.
    last: Vec<Quant>,
    since: i64,
    until: i64,
    /// The measured week an hour of the panes on each account, by input
    /// order, as of the last step.
    rate: Vec<f64>,
}

impl Feed {
    pub(super) fn new(seed: u64) -> Self {
        Feed { rng: super::oracle_tests::Rng(seed ^ 0x0FEE_D0FF_5EED_1234), last: Vec::new(), since: 0, until: 0, rate: Vec::new() }
    }

    fn out(&self, now: i64) -> bool {
        now > self.since && now < self.until
    }

    /// A step at `now`: while the feed is up, its reading is kept and an
    /// outage may start after it; while it is out, the speeds that push
    /// the old readings forward are taken.
    pub(super) fn step(&mut self, acc: &[(Quant, i64)], err: &[[f64; 2]], panes: &[P], now: i64, step_s: i64) {
        if self.out(now) {
            self.rate.clear();
            self.rate.extend(acc.iter().map(|(q, _)| panes.iter().filter(|p| p.on == q.id).map(|p| speeds(p, now)).map(|(f, n)| f + n).sum::<f64>()));
            return;
        }
        self.last = fresh(acc, err);
        self.since = now;
        if self.rng.next() < OUT_PER_H * step_s as f64 / 3600.0 {
            self.until = now + (OUT_S[0] + (OUT_S[1] - OUT_S[0]) * self.rng.next()) as i64;
        }
    }

    /// The accounts whose week renewal came after the last reading.
    fn renewed(&self, now: i64) -> Vec<bool> {
        let age_h = (now - self.since) as f64 / 3600.0;
        self.last.iter().map(|x| x.t > 0.0 && x.t - age_h <= 0.0).collect()
    }

    /// The accounts as the shell reads them while the feed is out: the
    /// last reading, its week pushed forward once it is older than the
    /// account limit; the clocks run on.
    fn stale(&self, now: i64) -> Vec<Quant> {
        let age = now - self.since;
        let stale = age > STALE_ACCOUNT_S;
        self.last
            .iter()
            .enumerate()
            .map(|(j, x)| {
                let r = if stale { (x.r - self.rate.get(j).copied().unwrap_or(0.0) * age as f64 / 3600.0).max(0.0) } else { x.r };
                let t = x.t - age as f64 / 3600.0;
                Quant { r, t, tf: x.tf - age as f64 / 3600.0, stale, ..x.clone() }
            })
            .collect()
    }
}

/// The recorded restricted use in six-hour buckets, weeks an hour: what
/// the shell hands level 1 as the fleet's buckets, and their highest as
/// the prudent rate.
fn buckets() -> Vec<f64> {
    hours().chunks_exact(6).map(|c| c.iter().map(|h| h[0]).sum::<f64>() / 6.0).collect()
}

/// A reading at `now` under `policy`: the planner, through the
/// scheduler's own driver, as the shell drives it (`shell`: at every
/// reading a full search when a trigger says one is due, else the
/// standing plan re-timed) or with a full search on the hour and after a
/// refusal; `refused`: a pane was refused since the last reading.
/// Returns the switches the pass handed the executor, when one ran.
#[allow(clippy::too_many_arguments)] // the loop's state, one by one
pub(super) fn step(pl: &mut Planner, (lim, pricing): (super::Limits, super::loop_price::Pricing), policy: Policy, read: &Read, panes: &[P], now: i64, refused: bool) -> Option<Vec<Watch>> {
    let Policy::Planner { bias, short, shell } = policy else { return None };
    let q = read.quants();
    let sp = handed(panes, now, [bias, short]);
    let asked: Vec<f64> = q.iter().map(|x| panes.iter().zip(&sp).filter(|(p, _)| p.on == x.id).map(|(_, s)| s[0] + s[1]).sum()).collect();
    let (f, _) = pl.calibrate(now, &q, &asked, read.stale_feed());
    pl.cadence = if shell { Cadence::Triggers } else { Cadence::Hourly };
    if !pl.wants(now, refused) {
        return None;
    }
    let b = if shell { [bias, short] } else { [bias, bias] };
    let mut out = Actions::default();
    with_input(read, panes, now, b, f, (lim, pricing), |i, outside| {
        let obs = Obs { now, input: i, refused, offers: 0, outside, digest: Some(now as u64), today: None };
        FRAMES.with(|f| f.borrow_mut().as_mut().map(|v| v.push(Frame::of(&obs))));
        drive::Policy::step(pl, &obs, &mut out);
        super::loop_wrong::record(i, &pl.standing, now, read.acc);
    });
    Some(out.watch)
}

/// The pane band the shell uses without a forecast: `[restricted, plain]`.
const BAND_LO: [f64; 2] = [0.3, 0.6];
const BAND_HI: [f64; 2] = [2.5, 1.5];

/// The level is the measured speed times `bias[0]`, the three-hour
/// speed the measured speed times `bias[1]`, and a pane is planned as
/// the shell plans it (`planned_speed`); `f` also gets the panes whose
/// three-hour speed is outside the band around their level.
/// Each pane's planned speed as the shell would hand it, before the
/// calibration factor.
fn handed(panes: &[P], now: i64, bias: [f64; 2]) -> Vec<[f64; 2]> {
    panes
        .iter()
        .map(|p| {
            let (fa, na) = speeds(p, now);
            let m = [fa, na];
            let (day, short) = (m.map(|x| x * bias[0]), m.map(|x| x * bias[1]));
            [0, 1].map(|c| planned_speed(day[c], short[c], BAND_LO[c], BAND_HI[c]))
        })
        .collect()
}

#[allow(clippy::too_many_arguments)] // the shell's inputs, one by one
fn with_input(read: &Read, panes: &[P], now: i64, bias: [f64; 2], factor: f64, (lim, pricing): (super::Limits, super::loop_price::Pricing), f: impl FnOnce(&Input, &[u64])) {
    let q = read.quants();
    let mut outside = Vec::new();
    for (k, p) in panes.iter().enumerate() {
        let (fa, na) = speeds(p, now);
        let m = [fa, na];
        let (day, short) = (m.map(|x| x * bias[0]), m.map(|x| x * bias[1]));
        if (0..2).any(|c| day[c] > 0.0 && (short[c] > day[c] * BAND_HI[c] || short[c] < day[c] * BAND_LO[c])) {
            outside.push(k as u64);
        }
    }
    let sp: Vec<[f64; 2]> = handed(panes, now, bias).into_iter().map(|s| s.map(|x| x * factor)).collect();
    let l1 = class_plan(&q, &sp);
    let renewed = read.renewed();
    let accounts: Vec<Account> = q.iter().enumerate().map(|(j, x)| Account { q: x.clone(), spare: l1.spare[j], price: l1.price[j].unwrap_or([0.0; 2]), renewed: renewed[j] }).collect();
    let ps: Vec<Pane> = panes
        .iter()
        .enumerate()
        .map(|(k, p)| {
            let since = p.planned.last().map_or(f64::INFINITY, |t| (now - t) as f64 / 3600.0);
            Pane {
                sid: k as u64,
                on: p.on,
                restricted: p.restricted,
                speed: sp[k],
                high: [sp[k][0] * 2.5, sp[k][1] * 1.5],
                low: [sp[k][0] * 0.3, sp[k][1] * 0.6],
                mean: sp[k],
                rewrite: super::loop_price::cost(pricing, if p.restricted { crate::quota::Class::Restricted } else { crate::quota::Class::Plain }, p.ctx),
                lost_work: 0.0,
                clean_per_h: RESTS[k],
                long_background: false,
                earliest_h: (lim.dwell_h - since).max(0.0),
                left: p.left.map(|(id, at)| (id, lim.dwell_h - (now - at) as f64 / 3600.0)),
                barred: Default::default(),
                switches_left: lim.switches_left(p.planned.iter().filter(|t| now - **t < WEEK).count(), p.planned.iter().filter(|t| now - **t < 86_400).count()),
                disturb_left: 4,
                attended: p.attended,
            }
        })
        .collect();
    let day = panes.iter().flat_map(|x| x.planned.iter()).filter(|at| now - **at < 86_400).count();
    let i = Input { accounts: &accounts, panes: &ps, young: [0.0; 2], window_full: KAPPA, pi: lim.pi(l1.pi), fleet_left: lim.fleet_per_day.saturating_sub(day), notices_left: lim.notices_per_hour, stale_feed: read.stale_feed(), limits: lim };
    f(&i, &outside);
}

/// Level 1 on accounts `q` with the panes' planned speeds `sp`, as the
/// planner's input hands it.
fn class_plan(q: &[Quant], sp: &[[f64; 2]]) -> level1::Level1 {
    let demand = [sp.iter().map(|x| x[0]).sum(), sp.iter().map(|x| x[1]).sum()];
    let b = buckets();
    let a_hi = b.iter().copied().fold(0.0, f64::max);
    level1::plan(&World { accounts: q, window_full: KAPPA, demand, prudent: a_hi.max(demand[0]), buckets: &b, offers: &[], closures: &[], last_pi: None })
}

/// Level 1's price of a point on each account, `[usable by every class,
/// plain only]`, on the accounts as they are at `now` and the panes'
/// measured speeds: what the planner reads a point there to be worth,
/// worked out the same whichever policy drives the run.
pub(super) fn lapse_prices(acc: &[(Quant, i64)], panes: &[P], now: i64) -> Vec<[f64; 2]> {
    let q: Vec<Quant> = acc.iter().map(|(x, renew)| Quant { t: (*renew - now) as f64 / 3600.0, tf: (*renew - now) as f64 / 3600.0, ..x.clone() }).collect();
    let l1 = class_plan(&q, &handed(panes, now, [1.0, 1.0]));
    l1.price.into_iter().map(|p| p.unwrap_or([0.0; 2])).collect()
}
