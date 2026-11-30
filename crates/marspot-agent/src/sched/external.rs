//! Use an account's meter shows that no local session accounts for: a
//! person on the web or the app, another machine.  It is demand like a
//! pane's, so it is estimated as a load of its own, per account, from
//! what the meter moved less what this machine is known to have used
//! between two readings, and handed on as a rate in the units a pane's
//! speed is in (weeks an hour, Fable and other models), which an
//! account's planner input can carry beside its panes'.
//!
//! The estimate is online: each span between two readings of one
//! account adds to decayed sums, so a recent span weighs more than an
//! old one, and the rate at any moment depends only on what came
//! before it.  A span whose meter is at its limit at either end says
//! nothing of demand (a refused account moves no further) and is left
//! out for that window; a span across a renewal or a reset is not
//! given at all.  The estimate is what the sums say, below zero too:
//! readings are rounded, so a short history can come out negative.
//!
//! Known bias: only the week and Fable windows are read.  A span in
//! which the five-hour window was at its limit is not left out, so the
//! meter standing still there reads as less outside use than there was.

use std::collections::BTreeMap;

/// A share used at or above this is at its limit.
pub const FULL: f64 = 0.995;

/// What one span between two readings of an account showed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    /// When it ended, unix seconds, and how long it was.
    pub to: i64,
    pub hours: f64,
    /// What the meter moved: the share of the week, and the share of
    /// the Fable window; `None` where that window was at its limit.
    pub meter: [Option<f64>; 2],
    /// What local sessions used on the account in it, weeks: Fable,
    /// other models.
    pub local: [f64; 2],
}

/// An account's use from outside, weeks an hour: Fable, other models.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rate {
    pub per_h: [f64; 2],
    /// The decayed hours each part rests on: the week's, the window's.
    pub hours: [f64; 2],
}

#[derive(Clone, Copy, Debug, Default)]
struct Sums {
    /// Week left over, window left over (in window shares), and the
    /// hours of each.
    week: f64,
    window: f64,
    hours: [f64; 2],
    last: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct External {
    /// Weight halves over this many hours.
    half_life_h: f64,
    /// The Fable window, in weeks.
    kappa: f64,
    by: BTreeMap<u8, Sums>,
}

impl External {
    pub fn new(half_life_h: f64, kappa: f64) -> External {
        External { half_life_h, kappa, by: BTreeMap::new() }
    }

    /// One span of account `acct`, given in time order.
    pub fn observe(&mut self, acct: u8, s: Span) {
        let e = self.by.entry(acct).or_default();
        let age = e.last.map_or(0.0, |t| (s.to - t).max(0) as f64 / 3600.0);
        let keep = crate::detmath::exp(-age * core::f64::consts::LN_2 / self.half_life_h);
        e.week *= keep;
        e.window *= keep;
        e.hours = e.hours.map(|h| h * keep);
        e.last = Some(s.to);
        if let Some(w) = s.meter[0] {
            e.week += w - s.local[0] - s.local[1];
            e.hours[0] += s.hours;
        }
        if let Some(v) = s.meter[1] {
            e.window += v - s.local[0] / self.kappa;
            e.hours[1] += s.hours;
        }
    }

    /// The estimate for `acct`; `None` before any span of it.  Fable
    /// from the window, other models from the week less that Fable.
    pub fn rate(&self, acct: u8) -> Option<Rate> {
        let e = self.by.get(&acct)?;
        let fable = if e.hours[1] > 0.0 { self.kappa * e.window / e.hours[1] } else { 0.0 };
        let week = if e.hours[0] > 0.0 { e.week / e.hours[0] } else { 0.0 };
        Some(Rate { per_h: [fable, week - fable], hours: e.hours })
    }
}

#[cfg(test)]
#[path = "external_tests.rs"]
mod tests;
