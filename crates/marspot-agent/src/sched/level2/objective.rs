//! The objective J: one number in points over the pane horizon, the
//! expectation over three demand scenarios of lapsed quota (the
//! restricted window weighted by `beta`), attended waiting (`eta`),
//! refusals (each one also `kappa0`: it moves the session as a switch
//! does), paid balance (`gamma`) less what is left at the end at
//! level 1's prices, plus each planned switch (`lambda` times its rewrite
//! and interruption, and `kappa0`) and each claim taken (`eps`).
//!
//! It is worked out alongside the money and stall hours, which still
//! decide every plan: J only goes on the plan's line, to be compared.
//!
//! The scenarios are the level (the mid one), the high band and the low
//! band, the forecast's quantiles of each pane's speed.  Fleet demand
//! below pane level (young panes, helpers) is the same in all three, as
//! it is at the high band.
//!
//! Units: weeks (`0.01` is a point), hours.

use super::ctx::Ctx;
use super::grid::Grid;
use super::shadow::Prices;
use super::sim::Sim;
use super::{Input, Pane, Profile, STALL_REFUSAL_H, Sched};

/// The scenarios' probabilities: low, level, high.
pub const Q: [f64; 3] = [0.3, 0.4, 0.3];
/// The band of a run in the low scenario; 0 is the level, 1 the high band.
pub const LOW: usize = 2;

/// One profile's weights.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    /// The measured rewrite and interruption of a switch, times this.
    pub lambda: f64,
    /// Each switch besides, weeks.
    pub kappa0: f64,
    /// A switch's gain is counted this far ahead, hours.
    pub horizon_h: f64,
    /// A new plan replaces the standing one when it gains this share of
    /// the gains of the switches it changes.
    pub theta: f64,
    /// A lapsed point of the restricted window costs this many.
    pub beta: f64,
    /// A point an attended pane waits costs this many more.
    pub eta: f64,
    /// A refusal of an attended pane, weeks; the stall of any refusal
    /// and of a switch, hours, priced at the pane's speed.
    pub rho_att: f64,
    pub tau_ref_h: f64,
    pub tau_resume_h: f64,
    /// A point paid from the balance costs this many.
    pub gamma: f64,
    /// Each claim taken, weeks: a full reset more than a Fable one, so
    /// the Fable one goes first at the same gain.
    pub eps_full: f64,
    pub eps_fable: f64,
    /// Room is priced by what using it costs the fleet (`h`, the shadow
    /// prices) in place of the lapse (`a`) and what is left (`e`).
    pub class_match: bool,
    /// A refusal costs what was measured: the rewrite and the stall to
    /// work again at the pane's speed (an attended pane's owner waits it
    /// out, `eta`); nothing besides.  The refused request wrote nothing,
    /// so no turn in flight is thrown away.
    pub measured_refusal: bool,
}

/// Seconds from a refusal to the pane working again, the median of 13
/// refusals in seven days of transcripts (the first reply after the
/// limit message; 8 of the 13 between 62 and 82 seconds).
pub const REFUSAL_STALL_S: f64 = 67.0;

impl Params {
    const BASE: Params = Params {
        lambda: 4.0,
        kappa0: 0.01,
        horizon_h: 12.0,
        theta: 0.25,
        beta: 1.0,
        eta: 1.0,
        rho_att: 0.02,
        tau_ref_h: STALL_REFUSAL_H,
        tau_resume_h: 0.05,
        gamma: 0.5,
        eps_full: 0.0002,
        eps_fable: 0.0001,
        class_match: false,
        measured_refusal: false,
    };
    pub const STEADY: Params = Params::BASE;
    pub const BALANCED: Params = Params { lambda: 2.0, kappa0: 0.003, horizon_h: 24.0, ..Params::BASE };
    pub const FULL: Params = Params { lambda: 1.0, kappa0: 0.001, horizon_h: 24.0, theta: 0.10, ..Params::BASE };

    /// Only what was measured: a switch is its rewrite and the turn in
    /// flight it cuts (no `lambda`, no `kappa0`), a refusal as
    /// `measured_refusal` says, room at its shadow price.  The turn in
    /// flight is the notice's minute at the pane's speed, charged once
    /// as the pane's `lost_work` (the simulator's switch as the use of
    /// the turn it cut), so no resume stall is added on top of it.
    pub const MEASURED: Params = Params {
        lambda: 1.0,
        kappa0: 0.0,
        horizon_h: 24.0,
        rho_att: 0.0,
        tau_ref_h: REFUSAL_STALL_S / 3600.0,
        tau_resume_h: 0.0,
        class_match: true,
        measured_refusal: true,
        ..Params::BASE
    };

    pub fn of(p: Profile) -> Params {
        match p {
            Profile::Steady => Params::STEADY,
            Profile::Balanced => Params::BALANCED,
            Profile::Full => Params::FULL,
        }
    }
}

impl Default for Params {
    fn default() -> Params {
        Params::of(Profile::default())
    }
}

/// A pane's two speeds in a run's band.
#[inline]
pub fn speeds_at(p: &Pane, band: usize) -> [f64; 2] {
    match band {
        0 => p.speed,
        1 => p.high,
        _ => p.low,
    }
}

/// What one run adds up toward J before the weights, weeks; speeds in
/// weeks an hour.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Run {
    /// Week and restricted window left at a renewal inside the horizon.
    pub lapsed_w: f64,
    pub lapsed_v: f64,
    /// Demand of attended panes on no account.
    pub waited_att: f64,
    /// At refusals: rewrites, the refused panes' speeds, attended panes.
    pub refused_rw: f64,
    pub refused_speed: f64,
    pub refused_att: u16,
    /// Refusals: each moves the session as a switch does.
    pub refused_n: u16,
    /// At refusals: the attended panes' speeds.
    pub refused_att_speed: f64,
    /// Use priced at the shadow prices of the room it took.
    pub class_cost: f64,
    /// What is left at the end, at level 1's prices.
    pub left_value: f64,
    /// At planned switches: rewrites, the panes' level speeds, the
    /// turns in flight thrown away, switches.
    pub switch_rw: f64,
    pub switch_speed: f64,
    pub switch_lost: f64,
    pub switches: u16,
}

/// J and its terms, weeks: `a` to `e` are expectations over the
/// scenarios, `f` and `g` belong to the plan.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct J {
    pub total: f64,
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub f: f64,
    pub g: f64,
    /// Use at the room's shadow prices (`Params::class_match`).
    pub h: f64,
}

impl J {
    /// From the runs of one plan at the low band, the level and the
    /// high band.  A run spends no paid balance (the accounts it plans refuse
    /// once the week is spent) and takes no claim (claims are level 1's),
    /// so `d` and `g` are nothing yet.
    pub fn of(w: &Params, runs: [&Run; 3]) -> J {
        let mut j = J::default();
        for (q, r) in Q.iter().zip(runs) {
            j.a += q * (r.lapsed_w + w.beta * r.lapsed_v);
            j.b += q * w.eta * r.waited_att;
            // a refusal is a switch at a moment nobody chose: it pays the
            // switch's own disturbance besides its rewrite and stall
            j.c += q * if w.measured_refusal {
                r.refused_rw + w.tau_ref_h * (r.refused_speed + w.eta * r.refused_att_speed)
            } else {
                w.lambda * r.refused_rw + w.tau_ref_h * r.refused_speed + w.rho_att * f64::from(r.refused_att) + w.kappa0 * f64::from(r.refused_n)
            };
            j.e -= q * r.left_value;
            j.h += q * r.class_cost;
        }
        let m = runs[1];
        j.f = w.lambda * (m.switch_rw + w.tau_resume_h * m.switch_speed + m.switch_lost) + w.kappa0 * f64::from(m.switches);
        j.total = if w.class_match { j.b + j.c + j.d + j.f + j.g + j.h } else { j.a + j.b + j.c + j.d + j.e + j.f + j.g };
        j
    }
}

/// J of exactly `scheds`: the three scenarios run, nothing else worked
/// out.
pub fn of_scheds(input: &Input, scheds: &[Sched]) -> J {
    let r = runs(input, scheds);
    J::of(&Params::of(input.limits.profile), [&r[0], &r[1], &r[2]])
}

/// J of exactly `scheds` under `w`, use priced at `prices`.
pub fn of_scheds_priced(input: &Input, scheds: &[Sched], w: &Params, prices: &Prices) -> J {
    let r = runs_priced(input, scheds, Some(prices));
    J::of(w, [&r[0], &r[1], &r[2]])
}

/// The runs of exactly `scheds` at the low band, the level and the high
/// band, for J under other weights.
pub fn runs(input: &Input, scheds: &[Sched]) -> [Run; 3] {
    runs_priced(input, scheds, None)
}

fn runs_priced(input: &Input, scheds: &[Sched], prices: Option<&Prices>) -> [Run; 3] {
    let g = Grid::new(input);
    let mut c = Ctx::new(input, &g);
    c.prices = prices;
    let mut s = Sim::new(&c);
    let mut runs = [Run::default(); 3];
    for (r, band) in runs.iter_mut().zip([LOW, 0, 1]) {
        s.run(&c, scheds, band);
        *r = s.j;
    }
    runs
}
