//! The windowed accounts' readings in a trace, cleaned, and what they
//! show between them: renewals, resets, and each account's use from one
//! break to the next.
//!
//! A reading's `week` and `fable` are the shares used, as measured at
//! its `measured_at`; the feed's own rows (`src=feed`, by window) are
//! not read here.  Between two readings of an account a
//! later renewal moment is a renewal (at the moment the earlier reading
//! named, or at the later reading if that is sooner); a share used that
//! falls without one is a reset: both shares to nothing is a full reset,
//! the Fable share falling alone or with part of the week a window
//! reset, and so is part of the week falling where the Fable share was
//! nothing already.  The account after a reset is what the reading after
//! it says; a renewal is the quota model's own.
//!
//! The Fable window renews with its week, but a reading taken at that
//! moment can have the week renewed and the Fable share still to come:
//! the share falling in the next one is that renewal's, not a reset.

use std::collections::BTreeMap;

use crate::sched::sim::trace::{acct, get};

/// A share used this much lower than the reading before is a reset.
const DROP: f64 = 0.05;
/// A share at or below this after a reset is spent nothing.
const ZERO: f64 = 0.02;
/// A renewal moment this much later than the reading before names is
/// a renewal.
const LATER_S: i64 = 60;
/// Readings show a renewal up to this long before its moment.
const EARLY_S: i64 = 900;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    /// When the account was measured (`measured_at`), and when the row
    /// was written.
    pub at: i64,
    pub row: i64,
    pub acct: u8,
    pub week: f64,
    pub fable: f64,
    /// When the week and the Fable window renew; `None` unknown.
    pub renews: Option<i64>,
    pub fable_renews: Option<i64>,
    /// The account answers (`open=0`: the feed has it refusing).
    pub open: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Break {
    Renewal,
    /// The Fable share of a renewal whose week was read before.
    FableRenewal,
    ResetFull,
    ResetWindow,
}

impl Break {
    pub fn reset(self) -> bool {
        matches!(self, Break::ResetFull | Break::ResetWindow)
    }
}

/// One account's readings from one break to the next.
#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub acct: u8,
    pub first: Reading,
    pub last: Reading,
    /// Readings in it.
    pub n: usize,
}

/// The windowed agent's readings, by time, each once.  Returns them and
/// how many rows repeated one.
pub fn readings(rows: &[(i64, &str, &str)], agent: &str) -> (Vec<Reading>, usize) {
    let mut all: Vec<Reading> = rows
        .iter()
        .filter(|r| r.1 == "read" && get(r.2, "agent") == Some(agent))
        .filter_map(|&(at, _, kv)| {
            let num = |k: &str| get(kv, k)?.parse::<f64>().ok();
            let when = |k: &str| get(kv, k)?.parse::<i64>().ok();
            Some(Reading { at: get(kv, "measured_at").and_then(|x| x.parse().ok()).unwrap_or(at), row: at, acct: acct(kv)?, week: num("week")?, fable: num("fable")?, renews: when("week_renews"), fable_renews: when("fable_renews"), open: get(kv, "open") != Some("0") })
        })
        .collect();
    marspot_sort::by(&mut all, |a, b| a.at.cmp(&b.at).then(a.acct.cmp(&b.acct)).then(a.row.cmp(&b.row)));
    let n = all.len();
    all.dedup();
    let dropped = n - all.len();
    (all, dropped)
}

/// A window renewing at `was` did by a reading at `at` that names `now`.
fn renewed(was: Option<i64>, now: Option<i64>, at: i64) -> bool {
    match (was, now) {
        (Some(a), Some(b)) => b > a + LATER_S,
        (Some(a), None) => a <= at + EARLY_S,
        (None, _) => false,
    }
}

/// What changed between two readings of one account.
pub fn between(a: &Reading, b: &Reading) -> Option<Break> {
    if renewed(a.renews, b.renews, b.at) {
        return Some(Break::Renewal);
    }
    let (week, fable) = (b.week < a.week - DROP, b.fable < a.fable - DROP);
    if !week && renewed(a.fable_renews, b.fable_renews, b.at) {
        return Some(Break::FableRenewal);
    }
    match (week, fable) {
        (true, _) if b.week <= ZERO && b.fable <= ZERO => Some(Break::ResetFull),
        (_, true) => Some(Break::ResetWindow),
        // a window reset leaves the Fable share at nothing
        (true, false) if b.fable <= ZERO => Some(Break::ResetWindow),
        (true, false) => Some(Break::ResetFull),
        _ => None,
    }
}

/// Each account's segments, and every break: when, account, which, and
/// the reading after it.
pub fn segments(rs: &[Reading]) -> (Vec<Segment>, Vec<(i64, u8, Break, Reading)>) {
    let mut by: BTreeMap<u8, Vec<Reading>> = BTreeMap::new();
    for r in rs {
        by.entry(r.acct).or_default().push(*r);
    }
    let (mut segs, mut breaks) = (Vec::new(), Vec::new());
    for (id, v) in by {
        let mut seg = Segment { acct: id, first: v[0], last: v[0], n: 1 };
        // the last reading, with the renewals last known where it names none
        let mut last = v[0];
        for r in &v[1..] {
            let b = between(&last, r);
            // a renewal is seen by readings minutes before the moment
            // they named: it happened by the first reading after it
            let at = if b == Some(Break::Renewal) { last.renews.map_or(r.at, |t| t.min(r.at)) } else { r.at };
            last = match b {
                Some(Break::Renewal) => *r,
                Some(Break::FableRenewal) => Reading { renews: r.renews.or(last.renews), ..*r },
                _ => Reading { renews: r.renews.or(last.renews), fable_renews: r.fable_renews.or(last.fable_renews), ..*r },
            };
            match b {
                Some(b) => {
                    breaks.push((at, id, b, *r));
                    segs.push(seg);
                    seg = Segment { acct: id, first: *r, last: *r, n: 1 };
                }
                None => {
                    seg.last = *r;
                    seg.n += 1;
                }
            }
        }
        segs.push(seg);
    }
    marspot_sort::by_key(&mut breaks, |b| (b.0, b.1));
    (segs, breaks)
}

/// Renewals the readings show, per account.
pub fn renewals(breaks: &[(i64, u8, Break, Reading)], accts: impl IntoIterator<Item = u8>) -> Vec<(u8, usize)> {
    accts.into_iter().map(|id| (id, breaks.iter().filter(|b| b.1 == id && b.2 == Break::Renewal).count())).collect()
}
