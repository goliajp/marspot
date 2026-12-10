//! A closed loop: simulated weeks in five-minute steps, demand drawn
//! hour by hour from the recorded fleet hours, panes resting at random
//! at their measured rates, every account renewing on its own clock.
//!
//! Two policies on the same draws:
//! - `Today`: at a rest the objective in force (`waste::decide`) may
//!   move the pane; a refused pane goes where it says.  Its speeds may be
//!   given wrong by the same factor as the planner's.
//! - `Planner`: a full search on the hour and after a refusal over the
//!   standing plan (inertia, commitments and pins as in the shell), from
//!   each pane's measured speed (blind to the draws ahead) times `bias`;
//!   or driven as the shell drives it: at every reading a full search
//!   when one of the shell's triggers is due, else the standing plan
//!   re-timed.  At a rest a standing switch whose window is open is
//!   taken; a refused pane goes where the objective says, as today.
//!
//! Money realised, the old measure (`Week::money`): every rewrite paid
//! (switches and refusals), plus the week lapsing at a renewal while
//! demand went unmet anywhere in the week before it.  The measure in J's
//! terms (`Week::total`, `loop_gauge`) charges a lapse against demand
//! its own account could have served, adds the use attended panes
//! waited for and the credits paid, and adds every point of week lapsing
//! at a counted renewal at level 1's price of a point on that account
//! (`Week::lapse_priced`, `loop_plan::lapse_prices`); `Week::total_bare`
//! is the measure without that term.  The world (`loop_kinds`)
//! says which panes need the Fable window, how the hours are scaled, and
//! whether a pane is attended and an agent paid from credits runs beside; `OLD` is the loop
//! its digests were recorded on.  Each run is two weeks and only the second is counted: a single
//! week from a cold start leaves the quota still on the accounts at its
//! end uncounted, and a policy that lapses less at the renewals but
//! leaves more at the end looked dearer than one that did the reverse.
//! `run_weeks` may hand each week to a policy of its own and count both.
//! Level 1 reads the recorded restricted use in six-hour buckets and
//! their highest as the prudent rate, as the shell hands it.
//!
//! Both policies read each account's week and restricted window with a
//! reading error of up to one point either way, drawn afresh every
//! reading from a stream of its own, so both see the same readings; an
//! account with nothing left reads empty.  Now and then the feed goes
//! out and both read the accounts as the shell does then.

use super::loop_plan::{Feed, Read, lapse_prices, step as drive};
use super::loop_credits::Credits;
use super::loop_gauge::Gauge;
use super::loop_kinds::{Desk, Kind, World};
use super::loop_rest::{refuse, rest};
use super::loop_serve::{renewals, serve};
use super::loop_price::{self, Pricing};
use super::oracle_tests::Rng;
use super::tests::KAPPA;
use crate::quota::speed::PaneUse;
use crate::quota::{Class, Quant};

const FIXTURE: &str = include_str!("../../../tests/fixtures/forecast_facts_20261126.tsv");
pub(super) const STEP: i64 = 300;
pub(super) const WEEK: i64 = 7 * 24 * 3600;
/// Transcript rests of a minute or more per busy hour, of eight panes
/// from the largest down.
pub(super) const RESTS: [f64; 8] = [19.7, 14.3, 11.2, 9.3, 6.6, 3.9, 2.4, 1.9];
/// Each pane's share of the fleet's plain and restricted use.
pub(super) const SHARE: [f64; 8] = [0.2, 0.17, 0.15, 0.13, 0.11, 0.1, 0.08, 0.06];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Policy {
    /// Today's rule, its speeds times `bias` at a rest.
    Today { bias: f64 },
    /// The planner, its level times `bias` and its three-hour speed
    /// times `short`: a full search on the hour and after a refusal, or
    /// (`shell`) as the shell drives it, at every reading a full search
    /// when a trigger is due and else a re-time.
    Planner { bias: f64, short: f64, shell: bool },
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Week {
    pub money: f64,
    pub unmet: f64,
    pub refusals: usize,
    pub switches: usize,
    /// Switches at a rest the fleet's daily limit counts: all of today's
    /// rule, the planner's not exempt (`super::Switch::exempt`) when it last
    /// handed them to the executor.
    pub counted: usize,
    /// A pane switched twice by plan inside six hours.
    pub double: usize,
    /// The money in parts: rewrites of switches, rewrites at refusals,
    /// week lapsing at renewals.
    pub switch_rw: f64,
    pub refusal_rw: f64,
    pub lapsed: f64,
    /// Switches and refusals of the restricted panes.
    pub switches_r: usize,
    pub refusals_r: usize,
    /// The restricted window lapsing at renewals, weeks, and planned
    /// switches of a pane inside the profile's own stay.
    pub fable_lapsed: f64,
    pub short_stay: usize,
    /// Switches at a rest of a pane whose context was at least `loop_price::LONG`, and pane steps spent that long and in all.
    pub long_switches: usize,
    pub long_steps: usize,
    pub steps: usize,
    /// The measure in J's terms (`loop_gauge`): the week left at the
    /// counted renewals, the week and the Fable window lapsing that short
    /// demand could have used, the use attended panes waited for, the
    /// credits paid and the credit-paid agent's use unserved, and the total.
    pub lapse_w: f64,
    pub lapse_w_charged: f64,
    pub lapse_f_charged: f64,
    pub unmet_att: f64,
    pub credits: f64,
    pub credits_unmet: f64,
    /// The week left at the counted renewals at level 1's price of a
    /// point on its account, the measure without that term, and with it.
    pub lapse_priced: f64,
    pub total_bare: f64,
    pub total: f64,
}

/// The fleet hours recorded, `[restricted, plain]` weeks an hour.
pub(super) fn hours() -> Vec<[f64; 2]> {
    FIXTURE.lines().filter_map(|l| l.strip_prefix("h\t")).filter_map(|l| {
        let f: Vec<f64> = l.split('\t').filter_map(|x| x.parse().ok()).collect();
        (f.len() == 3).then(|| [f[1], f[2]])
    }).collect()
}

pub(super) struct P {
    pub on: u8,
    pub restricted: bool,
    /// It uses the restricted window only.
    pub fable_only: bool,
    /// Someone attends it this hour.
    pub attended: bool,
    pub(super) used: PaneUse,
    pub(super) stalled: bool,
    pub planned: Vec<i64>,
    pub(super) moved_at: Option<i64>,
    pub left: Option<(u8, i64)>,
    /// Its context, tokens.
    pub ctx: u64,
}

impl P {
    pub(super) fn class(&self) -> Class {
        if self.restricted { Class::Restricted } else { Class::Plain }
    }
}

/// One point of reading error either way at most.
const READ_ERR: f64 = 0.01;

pub(super) fn run(seed: u64, policy: Policy) -> Week {
    run_with(seed, policy, super::Limits::STEADY)
}

/// The same run with the planner under `lim`.
pub(super) fn run_with(seed: u64, policy: Policy, lim: super::Limits) -> Week {
    run_priced(seed, policy, lim, Pricing::Fixed)
}

/// The same run with switches priced by `pricing`.
pub(super) fn run_priced(seed: u64, policy: Policy, lim: super::Limits, pricing: Pricing) -> Week {
    run_world(seed, policy, lim, pricing, World::OLD)
}

/// A run in `world`, steady limits, fixed prices.
pub(super) fn run_in(seed: u64, policy: Policy, world: World) -> Week {
    run_world(seed, policy, super::Limits::STEADY, Pricing::Fixed, world)
}

fn accounts(rng: &mut Rng) -> Vec<(Quant, i64)> {
    (0..8u8)
        .map(|k| {
            let r = 0.3 + 0.7 * rng.next();
            let renew = (5 + 21 * i64::from(k)) * 3600;
            (Quant { id: k + 1, r, f: KAPPA * (0.2 + 0.8 * rng.next()), t: 0.0, tf: 0.0, open: true, stale: false, five: None }, renew)
        })
        .collect()
}

fn panes(ctx: &[u64], world: World) -> Vec<P> {
    let mut panes: Vec<P> = (0..8)
        .map(|k| P {
            on: 1 + (k % 8) as u8,
            restricted: world.kinds[k] != Kind::Plain,
            fable_only: world.kinds[k] == Kind::Fable,
            attended: false,
            used: PaneUse::default(),
            stalled: false,
            planned: Vec::new(),
            moved_at: None,
            left: None,
            ctx: ctx[k],
        })
        .collect();
    for p in &mut panes {
        p.used.watched(-6 * 3600);
    }
    panes
}

/// What runs beside the fleet: the attended pane, credits, the gauge.
struct Side {
    desk: Option<Desk>,
    credits: Option<Credits>,
    gauge: Gauge,
}

/// Who drives each of the two weeks, and the moment counting starts:
/// `WEEK` counts the second week only, 0 both.
#[derive(Clone, Copy, Debug)]
pub(super) struct Weeks {
    pub drive: [Policy; 2],
    pub from: i64,
}

/// A run in `world` driven and counted as `weeks` says, steady limits,
/// fixed prices.
pub(super) fn run_weeks(seed: u64, weeks: Weeks, world: World) -> Week {
    run_driven(seed, weeks, super::Limits::STEADY, Pricing::Fixed, world)
}

/// The run in `world`: see the module's text.
pub(super) fn run_world(seed: u64, policy: Policy, lim: super::Limits, pricing: Pricing, world: World) -> Week {
    run_driven(seed, Weeks { drive: [policy; 2], from: WEEK }, lim, pricing, world)
}

fn run_driven(seed: u64, weeks: Weeks, lim: super::Limits, pricing: Pricing, world: World) -> Week {
    let mut rng = Rng(seed);
    let mut noise = Rng(seed ^ 0x5DEE_CE66_D1CE_4E5B);
    let mut err = vec![[0.0; 2]; 8];
    let hours = hours();
    let mut acc = accounts(&mut rng);
    let ctx = loop_price::starts(seed, 8, pricing);
    let mut panes = panes(&ctx, world);
    let mut w = Week::default();
    let mut planner = crate::sched::drive::Planner::default();
    let mut feed = Feed::new(seed);
    let steps = (2 * WEEK / STEP) as usize;
    let mut side = Side { desk: world.attended.then(|| Desk::new(seed)), credits: world.credits.then(|| Credits::new(seed)), gauge: Gauge::new(steps) };
    // the last moment demand went unmet; a renewal lapses as waste when
    // demand went unmet in the week before it
    let mut last_unmet: Option<i64> = None;
    let mut demand = [0.0; 2];
    // the committed switches the planner last handed the executor
    let mut watch = Vec::new();
    for step in 0..(2 * WEEK / STEP) {
        let now = step * STEP;
        let policy = weeks.drive[usize::from(now >= WEEK)];
        if now == weeks.from {
            w = Week { double: w.double, short_stay: w.short_stay, ..Week::default() };
        }
        if now % 3600 == 0 {
            demand = hours[rng.below(hours.len())];
            if let Some(d) = &mut side.desk {
                let at = d.hour(&SHARE);
                for (k, p) in panes.iter_mut().enumerate() {
                    p.attended = at == Some(k);
                }
            }
        }
        let priced = if now >= weeks.from && acc.iter().any(|(_, renew)| now >= *renew) { lapse_prices(&acc, &panes, now) } else { Vec::new() };
        renewals(&mut acc, now, (last_unmet, weeks.from), &priced, &mut side.gauge, &mut w);
        side.gauge.watch(&acc);
        for e in &mut err {
            *e = [READ_ERR * (2.0 * noise.next() - 1.0), READ_ERR * (2.0 * noise.next() - 1.0)];
        }
        feed.step(&acc, &err, &panes, now, STEP);
        if let Some(v) = drive(&mut planner, (lim, pricing), policy, &Read { acc: &acc, err: &err, feed: &feed, now }, &panes, now, false) {
            watch = v;
        }
        for (k, rate) in RESTS.iter().enumerate().take(panes.len()) {
            if rng.next() < 1.0 - crate::detmath::exp(-rate / 12.0) {
                rest(&Read { acc: &acc, err: &err, feed: &feed, now }, &mut panes, k, now, policy, (&planner.standing, &watch, lim.dwell_h, pricing), &mut w);
            }
        }
        let (refused, short) = serve(&mut acc, &mut panes, [demand[0] * world.scale[0], demand[1] * world.scale[1]], now, pricing, &mut w);
        if short[0] + short[1] > 1e-12 {
            last_unmet = Some(now);
        }
        super::loop_diag::pending(now, &planner.standing);
        side.gauge.served(short);
        if let Some(c) = &mut side.credits {
            let (paid, unmet) = c.step(now, demand[1], STEP);
            w.credits += paid;
            w.credits_unmet += unmet;
        }
        for k in 0..panes.len() {
            if panes[k].stalled {
                refuse(&Read { acc: &acc, err: &err, feed: &feed, now }, &mut panes, k, now, pricing, &mut w);
            }
        }
        if refused {
            if let Some(v) = drive(&mut planner, (lim, pricing), policy, &Read { acc: &acc, err: &err, feed: &feed, now }, &panes, now, true) {
                watch = v;
            }
        }
    }
    side.gauge.finish(&mut w);
    w
}

pub(super) fn speeds(p: &P, now: i64) -> (f64, f64) {
    let (f, n, _) = p.used.rate_or_default(now, if p.restricted { Class::Restricted } else { Class::Plain });
    (f, n)
}
