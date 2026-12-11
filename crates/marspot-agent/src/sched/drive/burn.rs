//! How fast each account's windows fill, from the feed's successive
//! readings, and how long an account lasts at that speed.
//!
//! The feed only says where a window stands. Telling a pane at the
//! last percent can leave it minutes when several panes share the
//! account: they are all refused soon after they hear it. What matters
//! is how long the account lasts, which takes its speed.

use std::collections::{HashMap, VecDeque};

use crate::quota::{FIVE_FULL, KAPPA_FABLE};
use crate::quota::room::{FIVE_HOUR_SPENT, Room, same_model};

/// One account's row of the usage feed, as far as speeds read it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    pub email: String,
    /// Shares used, 0 to 1; `None`: no reading.
    pub util_5h: Option<f64>,
    pub util_7d: Option<f64>,
    /// Unix seconds each window renews.
    pub reset_5h: Option<i64>,
    pub reset_7d: Option<i64>,
    /// Per-model caps, in feed order.
    pub caps: Vec<Cap>,
    /// Unix seconds the row was collected, and the caps were measured
    /// when they are older than the row.
    pub collected_at: i64,
    pub limits_as_of: Option<i64>,
    /// When the five-hour and the weekly figure were read, when the
    /// feed says and that is not the row's own time.
    pub as_of_5h: Option<i64>,
    pub as_of_7d: Option<i64>,
}

/// A per-model cap: its label as the feed writes it, share used, renewal.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cap {
    pub label: String,
    pub util: Option<f64>,
    pub reset: Option<i64>,
}

/// What is left of the week, or of the pane's model cap, when the
/// session is told. The feed counts in whole percent, so this is the
/// last step before full.
const LAST_OF_WEEK: f64 = 0.01;
/// The same step before the five-hour window counts as spent.
const LAST_OF_FIVE_HOURS: f64 = 1.0 - FIVE_HOUR_SPENT + 0.01;
/// The feed's figures are two-decimal fractions; `1.0 - 0.99` is a hair
/// over `0.01`.
const EPS: f64 = 1e-9;
/// A five-hour window never runs longer.
const FIVE_S: i64 = 5 * 3600;

/// When the five-hour window running at `now` ends, for a row reading
/// it to end at `reset`: no later than five hours on, an end read later
/// being wrong; and once the end read has passed the window has renewed
/// and the next one ends within five hours, not never.  `None` while no
/// end is read.
pub fn five_ends(reset: Option<i64>, now: i64) -> Option<i64> {
    reset.map(|r| if r > now { r.min(now + FIVE_S) } else { now + FIVE_S })
}

/// Is this account, for a pane on `model`, one step from refusing it?
pub fn nearly_out(room: &Room, model: Option<&str>) -> bool {
    if room.refused_for(model) {
        return false;
    }
    match room {
        Room::Known { .. } => {
            let (week, five_hours) = room.headroom_for(model);
            week.is_some_and(|w| w <= LAST_OF_WEEK + EPS) || five_hours <= LAST_OF_FIVE_HOURS + EPS
        }
        Room::Unknown => false,
    }
}

/// Readings older than this say nothing about the speed now, by the
/// clock: a feed that stopped, or one read again after a restart, does
/// not keep an old speed.
pub const LOOKBACK_S: i64 = 90 * 60;
/// The feed counts whole percent: over a shorter span one step reads
/// as a burst.
pub const MIN_SPAN_S: i64 = 30 * 60;
/// An account that cannot last this long at its speed is running short.
pub const SHORT_H: f64 = 2.0;
const MAX_SAMPLES: usize = 512;
/// A reading this much below the one before is a drop, not noise.
const DROP: f64 = 0.005;

/// One window's readings over the last `LOOKBACK_S`.
#[derive(Default, Debug, Clone)]
struct Series(VecDeque<(i64, f64)>);

impl Series {
    /// True when the reading is new.
    fn add(&mut self, at: i64, util: f64) -> bool {
        if at <= 0 {
            return false;
        }
        if let Some(&(last_at, last_u)) = self.0.back() {
            if at <= last_at {
                return false;
            }
            // readings do go down within a week, by as much as half of
            // it; the speed is measured from the drop
            if util < last_u - DROP {
                self.0.clear();
            }
        }
        self.0.push_back((at, util));
        while self.0.front().is_some_and(|(t, _)| *t < at - LOOKBACK_S) || self.0.len() > MAX_SAMPLES {
            self.0.pop_front();
        }
        true
    }

    /// Share of the window used per hour, once the readings span long
    /// enough to say and the newest is still recent at `now`.
    fn per_hour(&self, now: i64) -> Option<f64> {
        let (&(t0, u0), &(t1, u1)) = (self.0.front()?, self.0.back()?);
        (t1 - t0 >= MIN_SPAN_S && self.fresh(now)).then(|| (u1 - u0).max(0.0) * 3600.0 / (t1 - t0) as f64)
    }

    fn fresh(&self, now: i64) -> bool {
        self.0.back().is_some_and(|(t, _)| *t >= now - LOOKBACK_S)
    }
}

/// Every account's windows, by address and window label (`7d`, `5h`,
/// or a model cap's label in lower case).
#[derive(Default)]
pub struct Trends {
    series: HashMap<(String, String), Series>,
    changed: bool,
}

impl Trends {
    /// Take in what the feed reads now. A window the feed leaves out
    /// for a while keeps its readings until they age out.
    pub fn note(&mut self, accounts: &[Usage], now: i64) {
        for a in accounts {
            if let Some(u) = a.util_7d {
                self.add(&a.email, "7d", a.as_of_7d.unwrap_or(a.collected_at), u, now);
            }
            if let Some(u) = a.util_5h {
                self.add(&a.email, "5h", a.as_of_5h.unwrap_or(a.collected_at), u, now);
            }
            for m in &a.caps {
                if let Some(u) = m.util {
                    self.add(&a.email, &m.label.to_ascii_lowercase(), a.limits_as_of.unwrap_or(a.collected_at), u, now);
                }
            }
        }
        let before = self.series.len();
        self.series.retain(|_, s| s.fresh(now));
        self.changed |= self.series.len() != before;
    }

    /// A reading already past `LOOKBACK_S` at `now` is not taken: it
    /// would start a series that ages out at once, every scan.
    fn add(&mut self, mail: &str, label: &str, at: i64, util: f64, now: i64) {
        if at < now - LOOKBACK_S {
            return;
        }
        let key = (mail.to_string(), label.to_string());
        self.changed |= self.series.entry(key).or_default().add(at, util);
    }

    /// Every window's speed at `now`, for the sweep.
    pub fn speeds(&self, now: i64) -> Speeds {
        Speeds(self.series.iter().filter_map(|(k, s)| Some((k.clone(), s.per_hour(now)?))).collect())
    }

    /// One line per reading: `address label at util`.
    fn encode(&self) -> String {
        let mut keys: Vec<&(String, String)> = self.series.keys().collect();
        marspot_sort::all(&mut keys);
        let mut out = String::new();
        for k in keys {
            for (at, u) in &self.series[k].0 {
                out.push_str(&format!("{}\t{}\t{at}\t{u}\n", k.0, k.1));
            }
        }
        out
    }

    /// Read back what `encode` wrote; a line that does not parse is
    /// dropped.
    pub fn decode(text: &str) -> Self {
        let mut t = Trends::default();
        for l in text.lines() {
            let f: Vec<&str> = l.split('\t').collect();
            if let [mail, label, at, u] = f[..]
                && let (Ok(at), Ok(u)) = (at.parse(), u.parse())
            {
                t.add(mail, label, at, u, at);
            }
        }
        t.changed = false;
        t
    }

    /// The text to write, when a reading came in since the last write.
    pub fn changed(&mut self) -> Option<String> {
        std::mem::take(&mut self.changed).then(|| self.encode())
    }
}

/// Each window's share used per hour, as the scan measured it.
#[derive(Default, Debug, Clone)]
pub struct Speeds(HashMap<(String, String), f64>);

impl Speeds {
    pub fn per_hour(&self, mail: &str, label: &str) -> Option<f64> {
        self.0.get(&(mail.to_string(), label.to_string())).copied()
    }
}

/// Use per hour, in points of the week: all of it, and the part on
/// Fable, which also fills the Fable cap.
#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub struct Load {
    pub week: f64,
    pub fable: f64,
}

/// What an account looks like for a pane on `model`.
pub struct Outlook<'a> {
    pub speeds: &'a Speeds,
    pub account: &'a Usage,
    pub room: &'a Room,
    pub now: i64,
}

impl Outlook<'_> {
    /// Hours until the first window bounding a pane on `model` fills,
    /// with `added` more on it, or `None` while no such window's speed
    /// is known. `unknown` stands in for a window's own speed where it
    /// is not known yet. A window that renews before it fills never
    /// runs out. A point of the week is `1 / FIVE_FULL` of the five
    /// hours, whatever the model.
    pub fn hours_left(&self, model: Option<&str>, added: Load, unknown: Option<Load>) -> Option<f64> {
        self.bound(model, added, unknown, true)
    }

    /// `hours_left`, the five-hour window counted where `five`.
    fn bound(&self, model: Option<&str>, added: Load, unknown: Option<Load>, five: bool) -> Option<f64> {
        let Room::Known { util_5h, util_7d, models, .. } = self.room else { return None };
        let a = self.account;
        let mut least: Option<f64> = None;
        let mut window = |left: f64, reset: Option<i64>, speed: Option<f64>| {
            let Some(speed) = speed else { return };
            let h = if speed <= 0.0 { f64::INFINITY } else { left.max(0.0) / speed };
            let renews_first = reset.is_some_and(|r| r > self.now && ((r - self.now) as f64 / 3600.0) < h);
            let h = if renews_first { f64::INFINITY } else { h };
            least = Some(least.map_or(h, |l| l.min(h)));
        };
        if let Some(u) = util_7d {
            let speed = self.speeds.per_hour(&a.email, "7d").or(unknown.map(|u| u.week)).map(|s| s + added.week);
            window(1.0 - u, a.reset_7d, speed);
        }
        if let Some(u) = util_5h.filter(|_| five) {
            let speed = self.speeds.per_hour(&a.email, "5h").or(unknown.map(|u| u.week / FIVE_FULL)).map(|s| s + added.week / FIVE_FULL);
            window(FIVE_HOUR_SPENT - u, five_ends(a.reset_5h, self.now), speed);
        }
        if let Some(m) = model {
            let want = m.to_ascii_lowercase();
            for (label, u) in models {
                let Some(u) = u.filter(|_| same_model(&want, label)) else { continue };
                let cap = a.caps.iter().find(|x| x.label.eq_ignore_ascii_case(label));
                let speed = self.speeds.per_hour(&a.email, label).or(unknown.map(|u| u.fable / KAPPA_FABLE)).map(|s| s + added.fable / KAPPA_FABLE);
                window(1.0 - u, cap.and_then(|c| c.reset), speed);
            }
        }
        least
    }

    /// Is this account, for a pane on `model`, unable to last
    /// `SHORT_H` at the speed it is used? One step from out counts
    /// whatever the speed, which covers the half hour after a drop or
    /// a first reading before a speed is known.
    ///
    /// The five hours count only at that step (and when they shut before
    /// the next reading, `closing`): they refill within five hours, so
    /// leaving them hours before they fill sends the panes away from room
    /// they would have used and leaves the rest of the window to the one
    /// pane that stays.  The week and the model caps lapse for good and
    /// count at `SHORT_H`.
    pub fn short(&self, model: Option<&str>) -> bool {
        if *self.room == Room::Unknown || self.room.refused_for(model) {
            return false;
        }
        nearly_out(self.room, model) || self.bound(model, Load::default(), None, false).is_some_and(|h| h < SHORT_H)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_795_530_644;

    #[test]
    fn sched_drive_burn_speed_restarts_after_a_reading_drop() {
        let mut s = Series::default();
        for k in 0..=6 {
            s.add(NOW + k * 300, 0.40 + 0.01 * k as f64);
        }
        let before = s.per_hour(NOW + 1800).unwrap();
        assert!((before - 0.12).abs() < 1e-9, "{before}");
        // the reading falls by half: what went before says nothing now
        assert!(s.add(NOW + 2100, 0.20));
        assert_eq!(s.per_hour(NOW + 2100), None, "no span yet");
        for k in 1..=6 {
            s.add(NOW + 2100 + k * 300, 0.20 + 0.005 * k as f64);
        }
        let after = s.per_hour(NOW + 3900).unwrap();
        assert!((after - 0.06).abs() < 1e-9, "measured from the drop: {after}");
        assert!(!s.add(NOW, 0.9), "an older reading is not taken");
    }
}
