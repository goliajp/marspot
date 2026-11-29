//! The class plan per demand scenario: low, middle and high demand,
//! weighted `Q`.
//!
//! Each scenario is the flow problem with no reserve: the restricted
//! class served most, then the most demand.  That is the least weighted
//! unserved demand `(1 + β) U_r + U_p` any plan could reach in the
//! scenario: exactly so with no reset on offer, and with resets given
//! the claims `offers::choose` picks, which is not proven optimal.
//! Per scenario: that, what the least-unserved solution lets lapse at
//! the renewals inside the class horizon (`renewal_lapse`), what renewed
//! supply it still holds at the horizon's end (`held`), and per open
//! account the price of one more point at the end of the pane horizon.
//! Over the scenarios: the weighted prices and `unserved_min`, the
//! expected least weighted unserved demand.  Nothing decides by them yet.
//!
//! Lapse at the renewals alone does not compare two plans: a plan
//! serving less can let less lapse there (a restricted point drawn from
//! a lapsing window instead of a renewed one, the plain demand that
//! needed it left waiting), and a claimed reset adds supply whose unused
//! part lands in `held`.  Waste that a plan could avoid compares
//! `renewal_lapse + held` on both sides.  With no reset on offer the
//! least-unserved solution also lets the least weighted
//! `renewal_lapse + held` lapse.
//!
//! A restricted window holding more than the week left lapses the
//! excess whatever is done; it is in `renewal_lapse` as it is in the
//! readings, a constant of every plan.

use super::items::{Item, items_of};
use super::{H1, H2, POINT, Solved, World, offers, solve};
use crate::sched::forecast::band::{DEFAULT_PLAIN, DEFAULT_RESTRICTED};

/// Weights of the low, middle and high scenario: the 10%, 50% and 90%
/// quantiles standing for a continuous spread.
pub const Q: [f64; 3] = [0.3, 0.4, 0.3];
/// A point of the restricted window lapsing counts this many points of
/// the week lapsing.
pub const BETA: f64 = 1.0;

/// The low and high demand as multiples of the middle one, per class
/// `[restricted, plain]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    pub lo: [f64; 2],
    pub hi: [f64; 2],
}

impl Band {
    /// The forecast's band until seven days of facts exist.
    pub const DEFAULT: Band = Band { lo: [DEFAULT_RESTRICTED.0, DEFAULT_PLAIN.0], hi: [DEFAULT_RESTRICTED.1, DEFAULT_PLAIN.1] };

    /// The low, middle and high demand around `mid`.
    pub fn demand(&self, mid: [f64; 2]) -> [[f64; 2]; 3] {
        let at = |m: [f64; 2]| [mid[0] * m[0], mid[1] * m[1]];
        [at(self.lo), mid, at(self.hi)]
    }
}

/// One scenario's flow problem solved; amounts in weeks.
#[derive(Clone, Debug, PartialEq)]
pub struct Scenario {
    /// `[restricted, plain]`, weeks an hour.
    pub demand: [f64; 2],
    pub served: [f64; 2],
    /// Over the class horizon.
    pub unserved: [f64; 2],
    /// `[week, restricted window]` lapsing at the renewals inside the
    /// class horizon in the least-unserved solution.
    pub renewal_lapse: [f64; 2],
    /// `[week, restricted window]` left at the class horizon's end of
    /// what lasts past it.
    pub held: [f64; 2],
    /// Per open account `[every class, plain only]`: one more point at the
    /// end of the pane horizon cuts the weighted unserved demand by this
    /// many points.
    pub price: Vec<Option<[f64; 2]>>,
    /// Per open account `[Phi, N]`: one more point now, usable until the
    /// account renews, cuts the weighted unserved demand by this many
    /// points.  What drawing a point of the account now costs: nothing
    /// in a scenario where the account would lapse it unused.
    pub now_price: Vec<Option<[f64; 2]>>,
    pub claims: usize,
}

impl Scenario {
    /// `(1 + β) U_r + U_p`.
    pub fn weighted_unserved(&self) -> f64 {
        (1.0 + BETA) * self.unserved[0] + self.unserved[1]
    }

    /// `ℓ_week + β ℓ_window` with what is held at the horizon's end
    /// lapsing there: the waste two plans compare.
    pub fn weighted_lapse_to_end(&self) -> f64 {
        self.renewal_lapse[0] + self.held[0] + BETA * (self.renewal_lapse[1] + self.held[1])
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scenarios {
    /// Low, middle, high.
    pub each: [Scenario; 3],
    /// Per open account, the scenarios' prices weighted by `Q`.
    pub price: Vec<Option<[f64; 2]>>,
    /// The same of `Scenario::now_price`.
    pub now_price: Vec<Option<[f64; 2]>>,
    /// The expected least weighted unserved demand, weeks: what no plan
    /// can serve in each scenario, weighted by `Q`.  Not a bound of the
    /// pane schedule's cost.
    pub unserved_min: f64,
}

/// The flow problem of `w` at `demand`, with no reserve.
pub fn scenario(w: &World, demand: [f64; 2]) -> Scenario {
    let w = World { demand, prudent: 0.0, last_pi: None, ..*w };
    let base = items_of(w.accounts, w.window_full);
    let chosen = offers::choose(&w, &base);
    let s = solve(&w, chosen.items.clone());
    let served = s.served();
    let segs = s.grid.segs();
    let (renewal_lapse, held) = lapse(&w, &s);
    Scenario {
        demand,
        served,
        unserved: [0, 1].map(|k| (0..segs).map(|g| s.flow.unserved_of(k, g)).sum()),
        renewal_lapse,
        held,
        price: prices(&w, &chosen.items, served, [1.0 + BETA, 1.0]),
        now_price: now_prices(&w, &chosen.items, served, [1.0 + BETA, 1.0]),
        claims: chosen.claims.len(),
    }
}

/// The three scenarios of `w`, the low and high demand being `w`'s times `band`.
pub fn scenarios(w: &World, band: Band) -> Scenarios {
    let each = band.demand(w.demand).map(|d| scenario(w, d));
    let price = weighted(&each, |s| &s.price);
    let now_price = weighted(&each, |s| &s.now_price);
    let unserved_min = Q.iter().zip(&each).map(|(q, s)| q * s.weighted_unserved()).sum();
    Scenarios { each, price, now_price, unserved_min }
}

/// Per open account, the prices `of` each scenario weighted by `Q`.
fn weighted(each: &[Scenario; 3], of: impl Fn(&Scenario) -> &Vec<Option<[f64; 2]>>) -> Vec<Option<[f64; 2]>> {
    (0..of(&each[1]).len()).map(|a| of(&each[1])[a].map(|_| [0, 1].map(|k| Q.iter().zip(each).map(|(q, s)| q * of(s)[a].map_or(0.0, |p| p[k])).sum()))).collect()
}

/// `[week, restricted window]` lapsing inside the class horizon in `s`,
/// and held at its end.  The week loses what is left of an item; the
/// window what the restricted class did not draw of it, since the plain
/// class drawing a `Phi` item spends the week, not the window.
fn lapse(w: &World, s: &Solved) -> ([f64; 2], [f64; 2]) {
    let segs = s.grid.segs();
    let (mut out, mut held) = ([0.0; 2], [0.0; 2]);
    for (i, it) in s.grid.items.iter().enumerate() {
        let to = if it.lapses() { &mut out } else { &mut held };
        to[0] += s.flow.left[i];
        if it.restricted {
            to[1] += it.amount - s.flow.drawn_before(0, i, segs);
        }
    }
    for (a, q) in w.accounts.iter().enumerate() {
        let renews = q.t.max(0.0).min(q.tf.max(0.0)) <= H1 || s.grid.items.iter().any(|it| it.acct == a && it.lapses());
        let to = if renews { &mut out } else { &mut held };
        to[1] += (q.f - q.phi()).max(0.0);
    }
    (out, held)
}

/// Per open account, what one more point at the end of the pane horizon
/// adds to the demand served, each class weighted by `wt`, in points per
/// point.
pub(super) fn prices(w: &World, items: &[Item], base: [f64; 2], wt: [f64; 2]) -> Vec<Option<[f64; 2]>> {
    let total = wt[0] * base[0] + wt[1] * base[1];
    w.accounts
        .iter()
        .enumerate()
        .map(|(a, q)| {
            q.open.then(|| {
                [true, false].map(|restricted| {
                    let t = q.t.max(0.0);
                    let to = if t > H2 { t } else { t + 168.0 };
                    let mut more = items.to_vec();
                    more.push(Item::new(a, restricted, t > H2, H2, to, POINT));
                    let s = solve(w, more).served();
                    ((wt[0] * s[0] + wt[1] * s[1] - total) / POINT).max(0.0)
                })
            })
        })
        .collect()
}

/// Per open account, what one more point now, usable by every class
/// until the restricted window or the week renews, and usable by the
/// plain class only until the week renews, adds to the demand served,
/// each class weighted by `wt`, in points per point.
fn now_prices(w: &World, items: &[Item], base: [f64; 2], wt: [f64; 2]) -> Vec<Option<[f64; 2]>> {
    let total = wt[0] * base[0] + wt[1] * base[1];
    w.accounts
        .iter()
        .enumerate()
        .map(|(a, q)| {
            q.open.then(|| {
                [true, false].map(|restricted| {
                    let t = q.t.max(0.0);
                    let to = if restricted { t.min(q.tf.max(0.0)) } else { t };
                    let mut more = items.to_vec();
                    more.push(Item::new(a, restricted, true, 0.0, to, POINT));
                    let s = solve(w, more).served();
                    ((wt[0] * s[0] + wt[1] * s[1] - total) / POINT).max(0.0)
                })
            })
        })
        .collect()
}
