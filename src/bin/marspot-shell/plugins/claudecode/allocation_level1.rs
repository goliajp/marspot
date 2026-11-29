//! The planner's class plan over Claude's accounts, in shadow: worked
//! out when its inputs change (an account's reading or stored resets,
//! the hourly forecast) and logged as `sched.level1` when the line
//! changes; per account reserve/spare (`sched.level1.acct`), prices
//! (`sched.level1.price`) and the demand scenarios (`sched.level1.scen`)
//! each on their own line, logged when it changes.  Nothing decides by
//! it yet.
//!
//! Demand is the forecast's 24-hour fleet level per class, Fable's
//! floored by the readings' slope; before the forecast has a level, the
//! scan's own rates, rounded to a tenth of a point an hour so that the
//! plan is not worked out again at every scan.  The reserve is taken at
//! the forecast's highest six-hour Fable bucket, never below the level.
//! No Claude account reports a five-hour reading, so no account is
//! closed for an interval.  The low and high scenarios are the level
//! times the forecast's fleet band, its default before a forecast.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use marspot_agent::sched::forecast::Forecast;
use marspot_agent::sched::level1::{self, Band, Level1, Offer, World};

use super::allocation_inputs::AccountIn;
use super::allocation_view::View;
use crate::plugins::allocation::{KAPPA_FABLE, Quant};

/// A fallback rate is rounded to this, weeks an hour.
const ROUND: f64 = 0.001;

/// The plan's lines: the class plan, per account reserve/spare and
/// prices, the demand scenarios and the price of drawing a point now.
pub(super) const TAGS: [&str; 5] = ["sched.level1", "sched.level1.acct", "sched.level1.price", "sched.level1.scen", "sched.level1.nprice"];

#[derive(Default)]
pub(super) struct ClassPlan {
    key: Option<u64>,
    /// The last line logged under each of `TAGS`.
    said: [String; 5],
    last_pi: Option<f64>,
    /// The inputs and the plan last worked out, for level 2.
    last: Option<(Inputs, Level1)>,
}

/// What one plan is worked out from.
#[derive(Debug, PartialEq)]
pub(super) struct Inputs {
    pub accounts: Vec<Quant>,
    pub offers: Vec<Offer>,
    pub demand: [f64; 2],
    pub prudent: f64,
    pub buckets: Vec<f64>,
    pub band: Band,
}

/// The inputs from the scan's accounts and view, the forecast last
/// built, and `slope_f`, the Fable use the readings show.
pub(super) fn inputs(accounts: &[AccountIn], view: &View, forecast: Option<&Forecast>, slope_f: f64, now: i64) -> Inputs {
    let rate_on = |p: u8| view.panes.iter().filter(|r| r.1 == p).map(|r| r.3).sum();
    let level = |c: usize, scan: f64| forecast.and_then(|f| f.fleet[c].level).unwrap_or((scan / ROUND).round() * ROUND);
    let demand = [level(0, view.b_f).max(slope_f), level(1, view.b_n)];
    let a_hi = forecast.and_then(|f| f.fleet[0].a_hi).unwrap_or(0.0);
    Inputs {
        accounts: accounts.iter().map(|a| a.reading(now, rate_on(a.profile))).collect(),
        offers: accounts.iter().flat_map(|a| a.supply.iter().map(|s| Offer { account: a.profile, supply: *s })).collect(),
        demand,
        prudent: a_hi.max(demand[0]),
        buckets: forecast.map(|f| f.fleet[0].buckets.clone()).unwrap_or_default(),
        band: forecast.map_or(Band::DEFAULT, |f| Band { lo: f.fleet.each_ref().map(|c| c.band.lo), hi: f.fleet.each_ref().map(|c| c.band.hi) }),
    }
}

/// What changes the plan: the readings and resets as read, the
/// forecast's hour and the demand.
fn key(accounts: &[AccountIn], forecast: Option<&Forecast>, i: &Inputs) -> u64 {
    let mut h = DefaultHasher::new();
    for a in accounts {
        (a.profile, a.week_used.to_bits(), a.fable_used.map(f64::to_bits), a.week_renews, a.fable_renews, a.open, a.measured_at).hash(&mut h);
        format!("{:?}", a.supply).hash(&mut h);
    }
    forecast.map(|f| f.at).hash(&mut h);
    i.demand.map(f64::to_bits).hash(&mut h);
    h.finish()
}

impl ClassPlan {
    /// The inputs and the class plan last worked out.
    pub(super) fn last(&self) -> Option<&(Inputs, Level1)> {
        self.last.as_ref()
    }

    /// One scan: when the inputs changed, each of the plan's two lines
    /// (tag, text) that changed with them.
    pub(super) fn scan(&mut self, accounts: &[AccountIn], view: &View, forecast: Option<&Forecast>, slope_f: f64, now: i64) -> Vec<(&'static str, String)> {
        let i = inputs(accounts, view, forecast, slope_f, now);
        let key = key(accounts, forecast, &i);
        if i.accounts.is_empty() || self.key == Some(key) {
            return Vec::new();
        }
        self.key = Some(key);
        let w = World {
            accounts: &i.accounts,
            window_full: KAPPA_FABLE,
            demand: i.demand,
            prudent: i.prudent,
            buckets: &i.buckets,
            offers: &i.offers,
            closures: &[],
            last_pi: self.last_pi,
        };
        let plan = level1::plan_in(&w, i.band);
        self.last_pi = Some(plan.pi);
        let ids: Vec<u8> = i.accounts.iter().map(|q| q.id).collect();
        let scen = |f: fn(&level1::Scenarios, &[u8]) -> String| plan.scen.as_ref().map_or_else(String::new, |s| f(s, &ids));
        let lines = [plan.line(), plan.acct_line(&ids), plan.price_line(&ids), scen(level1::Scenarios::line), scen(level1::Scenarios::now_line)];
        self.last = Some((i, plan));
        let mut out = Vec::new();
        for ((tag, line), said) in TAGS.into_iter().zip(lines).zip(&mut self.said) {
            if line != *said {
                *said = line.clone();
                out.push((tag, line));
            }
        }
        out
    }
}

#[cfg(test)]
#[path = "allocation_level1_tests.rs"]
mod tests;
