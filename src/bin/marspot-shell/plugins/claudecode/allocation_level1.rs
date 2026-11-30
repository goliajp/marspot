//! The planner's class plan over Claude's accounts, in shadow: worked
//! out when its inputs change (an account's reading or stored resets,
//! the hourly forecast) and logged as `sched.level1` when the line
//! changes; per account reserve/spare (`sched.level1.acct`), prices
//! (`sched.level1.price`) and the demand scenarios (`sched.level1.scen`)
//! each on their own line, logged when it changes.  Nothing decides by
//! it yet.  How the plan is worked out and when its lines change is
//! `sched::drive::classes`; this reads the scan's accounts and rates for it.
//! No Claude account reports a five-hour reading, so no account is
//! closed for an interval.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use marspot_agent::sched::drive::classes::Classes;
use marspot_agent::sched::forecast::Forecast;
use marspot_agent::sched::level1::Level1;
#[cfg(test)]
use marspot_agent::sched::level1::{self, Band, World};
use marspot_agent::sched::level1::Offer;

use super::allocation_inputs::AccountIn;
use super::allocation_view::View;
#[cfg(test)]
use crate::plugins::allocation::{KAPPA_FABLE, Quant};

pub(super) use marspot_agent::sched::drive::classes::Inputs;
#[cfg(test)]
use marspot_agent::sched::drive::classes::TAGS;

#[derive(Default)]
pub(super) struct ClassPlan(Classes);

/// The inputs from the scan's accounts and view, the forecast last
/// built, and `slope_f`, the Fable use the readings show.
pub(super) fn inputs(accounts: &[AccountIn], view: &View, forecast: Option<&Forecast>, slope_f: f64, now: i64) -> Inputs {
    let rate_on = |p: u8| view.panes.iter().filter(|r| r.1 == p).map(|r| r.3).sum();
    let read = accounts.iter().map(|a| a.reading(now, rate_on(a.profile))).collect();
    let offers = accounts.iter().flat_map(|a| a.supply.iter().map(|s| Offer { account: a.profile, supply: *s })).collect();
    Inputs::new(read, offers, [view.b_f, view.b_n], forecast, slope_f)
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
        self.0.last()
    }

    /// One scan: when the inputs changed, each of the plan's lines
    /// (tag, text) that changed with them.
    pub(super) fn scan(&mut self, accounts: &[AccountIn], view: &View, forecast: Option<&Forecast>, slope_f: f64, now: i64) -> Vec<(&'static str, String)> {
        let i = inputs(accounts, view, forecast, slope_f, now);
        let key = key(accounts, forecast, &i);
        self.0.step(key, i)
    }
}

#[cfg(test)]
#[path = "allocation_level1_tests.rs"]
mod tests;
