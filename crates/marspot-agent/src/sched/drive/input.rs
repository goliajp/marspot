//! What level 2 plans on, from one scan: the class plan's accounts and
//! prices, the panes the forecast counts at pane level with their
//! levels and bands, and the rest of the fleet's use as demand below
//! pane level.
//!
//! A pane's level is the forecast's 24-hour mean per class, its
//! three-hour speed when that lies above the pane band around the mean,
//! the band's bottom when the three-hour speed lies below it (a pane
//! idle for three hours is not planned at nothing), and the scan's
//! measured speed before it has a mean; its high band is the level
//! times the pane band's high multiplier.  A switch costs what the
//! caller measured a switch to cost for the pane's context: the
//! conversation read again on the new account.  Lost work is the turn
//! in flight when the restart comes (`in_flight`), on top of that
//! re-read and never counted with it.  Background shells and watch loops
//! run for hours but use no quota, so how long they live is not a loss:
//! it only marks a pane as unlikely to rest (`long_background`).  The
//! dwell runs from the pane's last change of account, whoever made it;
//! a pin from the standing plan comes on top.

use super::clock::{self, DAY_S, WEEK_S};
use crate::quota::{Class, Quant};
use crate::sched::forecast::Forecast;
use crate::sched::level1::{H2, Level1};
use crate::sched::level2::exec::NOTICE_S;
use crate::sched::level2::standing::Standing;
use crate::sched::level2::{Account, Limits, Pane, planned_speed};

/// Background work this long or longer is long, seconds.
const LONG_BACKGROUND_S: u32 = 900;
/// Disturbing actions a pane may take in a day.
const DISTURB_PER_DAY: u8 = 4;
/// Panes planned at pane level at most.
pub const PANES_CAP: usize = 64;

#[cfg(test)]
thread_local! {
    /// Set: `build` prices a pane's lost work as the planner before
    /// `in_flight` did, its background work's length at its plain
    /// speed, which is nothing where a pane has no background work.  Per
    /// thread, so a test comparing the two plans leaves the tests beside
    /// it alone.
    pub static UNPRICED_CUT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// One pane as the scan read it.
pub struct Row {
    pub sid: u64,
    pub on: u8,
    pub class: Class,
    /// Its measured speed, and of it the restricted model's.
    pub rate: f64,
    pub restricted: f64,
    pub bound_at: Option<i64>,
    /// The account it was on before, and when it left it.
    pub left: Option<(u8, i64)>,
    /// Its moves at a rest or a refusal in the last week and the last day.
    pub moved: [usize; 2],
    /// What a switch rewrites, weeks.
    pub rewrite: f64,
    pub attended: bool,
}

/// Level 2's inputs, owned.
pub struct Built {
    pub accounts: Vec<Account>,
    pub panes: Vec<Pane>,
    pub young: [f64; 2],
    pub pi: f64,
    pub fleet_left: usize,
    pub stale_feed: bool,
    /// Panes whose three-hour speed is outside their band.
    pub outside: Vec<u64>,
}

/// What the scan read besides its panes.
pub struct Scan<'a> {
    pub now: i64,
    pub forecast: Option<&'a Forecast>,
    pub accounts: &'a [Quant],
    pub level1: &'a Level1,
    pub standing: &'a Standing,
    pub limits: &'a Limits,
    /// Switches made today and pending.
    pub moved_today: usize,
    pub stale_feed: bool,
}

/// Of moves made at `times`, those in the last week and the last day.
pub fn moved<'a>(times: impl Iterator<Item = &'a i64> + Clone, now: i64) -> [usize; 2] {
    [WEEK_S, DAY_S].map(|span| times.clone().filter(|t| clock::within(now, **t, span)).count())
}

/// The quota a restart throws away of the turn in flight, weeks: the
/// reply being written when it comes, which the new account writes
/// again.  Replies finished before it are in the transcript and only
/// read again (the rewrite).  The reply cut is taken to have run the
/// notice's minute the session was given to finish.  A pane busy a
/// share `b` of the time spends `speed / b` while busy and is cut
/// mid-reply with chance `b`, so the expectation is a minute at its
/// planned `speed`, whatever `b` is.
pub fn in_flight(speed: [f64; 2]) -> f64 {
    (speed[0] + speed[1]) * NOTICE_S as f64 / 3600.0
}

pub fn build(s: &Scan, rows: &[Row]) -> Built {
    let (now, lim, l1) = (s.now, s.limits, s.level1);
    // hours to a renewal at or below zero mean it passed after the
    // reading; the shell itself moves a passed renewal on to the next
    // one when it reads the feed, so only simulated inputs get here
    let accounts = s.accounts.iter().enumerate().map(|(j, q)| Account { q: q.clone(), spare: l1.spare[j], price: l1.price[j].unwrap_or([0.0, 0.0]), renewed: q.t <= 0.0 }).collect();
    let mut young = [0.0; 2];
    let mut panes = Vec::new();
    let mut outside = Vec::new();
    let band = s.forecast.map_or([2.5, 1.5], |f| [f.pane_band[0].hi, f.pane_band[1].hi]);
    let lo = s.forecast.map_or([0.3, 0.6], |f| [f.pane_band[0].lo, f.pane_band[1].lo]);
    for r in rows {
        let fc = s.forecast.and_then(|f| f.panes.iter().find(|p| p.sid == r.sid));
        let Some(fp) = fc.filter(|p| p.counts).filter(|_| panes.len() < PANES_CAP) else {
            young[0] += r.restricted;
            young[1] += r.rate - r.restricted;
            continue;
        };
        let level = |c: usize, scan: f64| if fp.day[c] > 0.0 { planned_speed(fp.day[c], fp.short[c], lo[c], band[c]) } else { scan };
        let speed = [level(0, r.restricted), level(1, r.rate - r.restricted)];
        if (0..2).any(|c| fp.day[c] > 0.0 && (fp.short[c] > fp.day[c] * band[c] || fp.short[c] < fp.day[c] * lo[c])) {
            outside.push(r.sid);
        }
        let hours = |at: i64| (now - at) as f64 / 3600.0;
        let since = r.bound_at.map_or(f64::INFINITY, hours);
        let pinned = s.standing.pinned_h(r.sid, now).unwrap_or(0.0);
        panes.push(Pane {
            sid: r.sid,
            on: r.on,
            restricted: r.class == Class::Restricted,
            speed,
            high: [speed[0] * band[0], speed[1] * band[1]],
            low: [speed[0] * lo[0], speed[1] * lo[1]],
            mean: [0, 1].map(|c| if fp.day[c] > 0.0 { fp.day[c] } else { speed[c] }),
            rewrite: r.rewrite,
            lost_work: in_flight(speed),
            clean_per_h: fp.clean_per_h,
            long_background: fp.background_s.is_some_and(|s| s >= LONG_BACKGROUND_S),
            earliest_h: (lim.dwell_h - since).max(0.0).max(pinned).min(H2),
            left: r.left.map(|(id, at)| (id, lim.dwell_h - hours(at))),
            barred: Default::default(),
            switches_left: lim.switches_left(r.moved[0], r.moved[1]),
            disturb_left: DISTURB_PER_DAY,
            attended: r.attended,
        });
        #[cfg(test)]
        if UNPRICED_CUT.get() {
            panes.last_mut().expect("pushed above").lost_work = speed[1] * f64::from(fp.background_s.unwrap_or(0)) / 3600.0;
        }
    }
    Built { accounts, panes, young, pi: lim.pi(l1.pi), fleet_left: lim.fleet_per_day.saturating_sub(s.moved_today), stale_feed: s.stale_feed, outside }
}

#[cfg(test)]
#[path = "input_tests.rs"]
mod tests;
