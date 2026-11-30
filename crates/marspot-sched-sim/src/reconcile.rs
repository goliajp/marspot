//! The collector's self-checks: the same use counted from two sources
//! that share no parsing path.
//!
//! 1. Each hour, the points of the event log's `used` lines against the
//!    points Claude's own records give for the same hour.  The records
//!    are summed over every session, the log only over panes the shell
//!    watched, so an hour can differ by sessions run outside a pane.
//!    A report line, not a gate: per pane and hour, `gate` does the
//!    same for the sessions `panes` can put on a pane.
//! 2. Each hour, the log's points against `alloc_hours`, which the shell
//!    sums from the same lines once the hour ends.

use std::collections::{BTreeMap, BTreeSet};

use crate::words::HOUR;

/// Points per hour from one source.
pub type Hours = BTreeMap<i64, f64>;

/// How two sources compare over the hours both cover.
#[derive(Debug, Default, PartialEq)]
pub struct Compared {
    pub hours: usize,
    /// Hours whose difference is at most 2% of the larger, or under
    /// 0.01 points.
    pub within: usize,
    pub a_total: f64,
    pub b_total: f64,
    /// Each hour: start, a, b.
    pub rows: Vec<(i64, f64, f64)>,
}

impl Compared {
    pub fn share_within(&self) -> f64 {
        if self.hours == 0 { 0.0 } else { self.within as f64 / self.hours as f64 }
    }
}

/// The hours in `range` (both ends included) that either source has.
pub fn compare(a: &Hours, b: &Hours, range: (i64, i64)) -> Compared {
    let keys: BTreeSet<i64> = a.keys().chain(b.keys()).copied().filter(|h| *h >= range.0 && *h <= range.1).collect();
    let mut c = Compared::default();
    for h in keys {
        let (x, y) = (a.get(&h).copied().unwrap_or(0.0), b.get(&h).copied().unwrap_or(0.0));
        c.hours += 1;
        if (x - y).abs() <= (0.02 * x.max(y)).max(0.01) {
            c.within += 1;
        }
        c.a_total += x;
        c.b_total += y;
        c.rows.push((h, x, y));
    }
    c
}

pub fn hour_of(at: i64) -> i64 {
    at - at.rem_euclid(HOUR)
}

/// `alloc_hours` lines, `at hour fable=… other=… …`, as points per hour.
pub fn alloc_hours(text: &str, out: &mut Hours) {
    for l in text.lines() {
        let mut f = l.split('\t');
        let (Some(at), Some("hour"), Some(rest)) = (f.next().and_then(|s| s.parse::<i64>().ok()), f.next(), f.next()) else { continue };
        let pts: f64 = rest.split(' ').filter_map(|w| w.split_once('=')).filter(|(k, _)| matches!(*k, "fable" | "other")).filter_map(|(_, v)| v.parse::<f64>().ok()).sum();
        out.insert(at, pts);
    }
}
