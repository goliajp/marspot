//! The reconciliation gate: per pane and hour, on the runs of lines a
//! session matched exactly, the event log's points against the
//! session's in Claude's records.  It passes when at least 90% of those
//! pane-hours differ by at most 2% and the totals by at most 2%.
//!
//! Only `used` lines that carry `cell=` (the five-minute cell of the
//! replies' own times) are dated by when the tokens were spent, and
//! only the hours after the hour of the first such line are judged.  A
//! pane-hour before that, or with an older line (dated by when the shell
//! wrote it, up to five minutes late), is shown on its own: as written,
//! and simulated as if dated by reply time, each line's points spread
//! over the hours of its session's replies in its span, in proportion
//! to their points.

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
    /// The other pane-hours, as written.
    pub older: Compared,
    /// The same pane-hours, simulated as dated by reply time.
    pub older_simulated: Compared,
}

/// Whether `c` meets the gate; false with no pane-hour to judge.
pub fn passes(c: &Compared) -> bool {
    c.hours > 0 && c.share_within() >= WITHIN_MIN && total_diff(c).abs() <= TOTAL_MAX
}

/// The log's total against the records', as a share of the records'.
pub fn total_diff(c: &Compared) -> f64 {
    if c.b_total > 0.0 { (c.a_total - c.b_total) / c.b_total } else if c.a_total > 0.0 { 1.0 } else { 0.0 }
}

/// The pane's log points with each line of a pane-hour `moved` takes
/// spread from the hour it was written in over the hours of its
/// session's replies in its span; a line with no reply there stays.
fn rebucket(found: &Found, log: &PaneHours, moved: &dyn Fn(&str, i64) -> bool, replies: &Replies) -> PaneHours {
    let mut out = log.clone();
    for (sid, hits) in found {
        for h in hits.iter().filter(|h| moved(sid, hour_of(h.at))) {
            let Some(r) = replies.get(&h.session) else { continue };
            let pts: Vec<(i64, f64)> = span(r, &h.model, h.lo, h.at).map(|(at, m, t)| (hour_of(*at), marspot_agent::prices::weeks(m.as_str(), t) * 100.0)).collect();
            let all: f64 = pts.iter().map(|p| p.1).sum();
            if all <= 0.0 {
                continue;
            }
            *out.entry((sid.clone(), hour_of(h.at))).or_default() -= h.pts;
            for (hour, p) in pts {
                *out.entry((sid.clone(), hour)).or_default() += h.pts * p / all;
            }
        }
    }
    out
}

/// `older`: the pane-hours holding a line without `cell=`; `first_cell`:
/// when the first line with one was written.
pub fn judge(found: &Found, log: &PaneHours, records: &PaneHours, older: &BTreeSet<(String, i64)>, first_cell: Option<i64>, replies: &Replies) -> Gate {
    let judged = |sid: &str, h: i64| first_cell.is_some_and(|c| h > hour_of(c)) && !older.contains(&(sid.to_string(), h));
    let not = |sid: &str, h: i64| !judged(sid, h);
    let simulated = rebucket(found, log, &not, replies);
    Gate {
        judged: compare_runs(found, log, records, &judged),
        older: compare_runs(found, log, records, &not),
        older_simulated: compare_runs(found, &simulated, records, &not),
    }
}
