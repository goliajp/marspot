//! The reconciliation gate: per pane and hour, on the runs of lines a
//! session matched exactly, the event log's points against the
//! session's in Claude's records.  It passes when at least 90% of those
//! pane-hours differ by at most 2% and the totals by at most 2%.
//!
//! Only `used` lines that carry `cell=` (the five-minute cell of the
//! replies' own times) are dated by when the tokens were spent.  Older
//! lines are dated by when the shell wrote them, up to five minutes
//! late, so a pane-hour with any older line is left out of the gate and
//! shown on its own: as written, and estimated by putting each matched
//! older line's tokens on the hours of the replies it sums.

use std::collections::BTreeSet;

use crate::panes::{Found, PaneHours, Replies, compare_runs, span};
use crate::reconcile::{Compared, hour_of};

/// Share of pane-hours that must be within 2%.
pub const WITHIN_MIN: f64 = 0.90;
/// Largest difference of the totals, as a share of the records'.
pub const TOTAL_MAX: f64 = 0.02;

#[derive(Debug, Default)]
pub struct Gate {
    /// Pane-hours of lines dated by reply time: the gate.
    pub judged: Compared,
    /// Pane-hours with older lines, as written.
    pub older: Compared,
    /// The same pane-hours, older matched lines moved to their replies' hours.
    pub older_estimated: Compared,
}

/// Whether `c` meets the gate; false with no pane-hour to judge.
pub fn passes(c: &Compared) -> bool {
    c.hours > 0 && c.share_within() >= WITHIN_MIN && total_diff(c).abs() <= TOTAL_MAX
}

/// The log's total against the records', as a share of the records'.
pub fn total_diff(c: &Compared) -> f64 {
    if c.b_total > 0.0 { (c.a_total - c.b_total) / c.b_total } else if c.a_total > 0.0 { 1.0 } else { 0.0 }
}

/// The pane's log points with each matched older line moved from the
/// hour it was written in to the hours of the replies it sums.
fn rebucket(found: &Found, log: &PaneHours, older: &BTreeSet<(String, i64)>, replies: &Replies) -> PaneHours {
    let mut out = log.clone();
    for (sid, hits) in found {
        for h in hits.iter().filter(|h| older.contains(&(sid.clone(), hour_of(h.at)))) {
            let Some(r) = replies.get(&h.session) else { continue };
            for (at, model, t) in span(r, &h.model, h.lo, h.at) {
                let pts = marspot_agent::prices::weeks(model.as_str(), t) * 100.0;
                *out.entry((sid.clone(), hour_of(h.at))).or_default() -= pts;
                *out.entry((sid.clone(), hour_of(*at))).or_default() += pts;
            }
        }
    }
    out
}

/// `older`: the pane-hours holding a line without `cell=`.
pub fn judge(found: &Found, log: &PaneHours, records: &PaneHours, older: &BTreeSet<(String, i64)>, replies: &Replies) -> Gate {
    let is_older = |sid: &str, h: i64| older.contains(&(sid.to_string(), h));
    let estimated = rebucket(found, log, older, replies);
    Gate {
        judged: compare_runs(found, log, records, &|s, h| !is_older(s, h)),
        older: compare_runs(found, log, records, &is_older),
        older_estimated: compare_runs(found, &estimated, records, &is_older),
    }
}
