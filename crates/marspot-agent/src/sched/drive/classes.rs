//! Level 1 (the class plan) as a pass drives it: its inputs from the
//! readings as of now, the offers, the scan's own rates and the
//! forecast, worked out again only when what the caller read changed,
//! and each of its lines handed back when it changed.
//!
//! Demand is the forecast's 24-hour fleet level per class, the
//! restricted class's floored by the readings' slope; before the
//! forecast has a level, the scan's own rates, rounded to a tenth of a
//! point an hour so that the plan is not worked out again at every scan.
//! The reserve is taken at the forecast's highest six-hour restricted
//! bucket, never below the level.  No account is closed for an interval.
//! The low and high scenarios are the level times the forecast's fleet
//! band, its default before a forecast.

use crate::quota::{KAPPA_FABLE, Quant};
use crate::sched::forecast::Forecast;
use crate::sched::level1::{self, Band, Level1, Offer, World};

/// A fallback rate is rounded to this, weeks an hour.
pub const ROUND: f64 = 0.001;

/// The plan's lines: the class plan, per account reserve/spare and
/// prices, the demand scenarios and the price of drawing a point now.
pub const TAGS: [&str; 5] = ["sched.level1", "sched.level1.acct", "sched.level1.price", "sched.level1.scen", "sched.level1.nprice"];

/// What one plan is worked out from.
#[derive(Debug, PartialEq)]
pub struct Inputs {
    pub accounts: Vec<Quant>,
    pub offers: Vec<Offer>,
    pub demand: [f64; 2],
    pub prudent: f64,
    pub buckets: Vec<f64>,
    pub band: Band,
}

impl Inputs {
    /// `accounts` as read now, `offers` their stored resets, `scan` the
    /// scan's own rates per class, `slope_f` the restricted use the
    /// readings show.
    pub fn new(accounts: Vec<Quant>, offers: Vec<Offer>, scan: [f64; 2], forecast: Option<&Forecast>, slope_f: f64) -> Inputs {
        let level = |c: usize, scan: f64| forecast.and_then(|f| f.fleet[c].level).unwrap_or((scan / ROUND).round() * ROUND);
        let demand = [level(0, scan[0]).max(slope_f), level(1, scan[1])];
        let a_hi = forecast.and_then(|f| f.fleet[0].a_hi).unwrap_or(0.0);
        Inputs {
            accounts,
            offers,
            demand,
            prudent: a_hi.max(demand[0]),
            buckets: forecast.map(|f| f.fleet[0].buckets.clone()).unwrap_or_default(),
            band: forecast.map_or(Band::DEFAULT, |f| Band { lo: f.fleet.each_ref().map(|c| c.band.lo), hi: f.fleet.each_ref().map(|c| c.band.hi) }),
        }
    }
}

#[derive(Default)]
pub struct Classes {
    key: Option<u64>,
    /// The last line handed back under each of `TAGS`.
    said: [String; 5],
    last_pi: Option<f64>,
    /// The inputs and the plan last worked out, for level 2.
    last: Option<(Inputs, Level1)>,
}

impl Classes {
    /// The inputs and the class plan last worked out.
    pub fn last(&self) -> Option<&(Inputs, Level1)> {
        self.last.as_ref()
    }

    /// One pass on `i`; `key` digests what the caller read (readings,
    /// stored resets, the forecast's hour, the demand).  When it changed,
    /// each of the plan's lines (tag, text) that changed with it.
    pub fn step(&mut self, key: u64, i: Inputs) -> Vec<(&'static str, String)> {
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
