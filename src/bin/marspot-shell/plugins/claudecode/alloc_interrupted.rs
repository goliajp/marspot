//! What a move costs a pane's background tasks.
//!
//! A move restarts the pane's claude on another account, which ends the
//! background tasks its transcript shows running.  Each move of a pane
//! with tasks running writes one `interrupted` fact next to its `moved`
//! fact: `tasks=<n> oldest_s=<s> why=<reason> shells=<n> agents=<n>
//! agent_tokens=<n|->`, under the account the pane left, the one the
//! tasks ran on.  The tasks are those of the last scan, counted as the
//! `boundary` row counts them, by kind, with the subagents' contexts at
//! their last replies read; the oldest one's age is taken at the move.
//!
//! Whether tasks ran again is not a fact of its own: the pane's next
//! `boundary` row says what runs at its next turn end and since when,
//! and `again` reads it from there.

use super::allocation_events::Event;
use super::allocation_turns::Open;

/// Its day takes the share of a kind not named in the budget: at most
/// one per move, each shorter than a move, and moves wrote 15 KiB on
/// their busiest day.
pub(super) const KIND: &str = "interrupted";

/// The `interrupted` detail of a move made for `why` while the pane ran
/// `open`'s tasks; none when nothing ran or the scan did not list it.
pub(super) fn detail(open: Option<Open>, why: &str) -> Option<String> {
    let o = open.filter(|o| o.tasks > 0)?;
    let oldest = o.oldest_s.map_or_else(|| "-".to_string(), |s| s.to_string());
    Some(format!("tasks={} oldest_s={oldest} why={why}{}", o.tasks, super::allocation_more::task_words(&o)))
}

/// An `interrupted` fact and the pane's next `boundary` row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), expect(dead_code, reason = "read off line from the facts; nothing in the shell reads it yet"))]
pub(super) struct Again {
    pub sid: u64,
    /// When the move interrupted the tasks.
    pub at: i64,
    /// The next `boundary` row of the pane, if one was written before
    /// the pane was interrupted again.
    pub boundary_at: Option<i64>,
    /// Seconds after the move that the oldest task running at that row
    /// started; `None` when none running there started after the move.
    pub after_s: Option<i64>,
}

/// Each `interrupted` fact of `events`, in the order they were written,
/// with what its pane ran at its next turn end.  A task that started
/// and ended before that turn end is not seen, nor one started in a
/// later turn.
#[cfg_attr(not(test), expect(dead_code, reason = "read off line from the facts; nothing in the shell reads it yet"))]
pub(super) fn again(events: &[Event]) -> Vec<Again> {
    let mut out: Vec<Again> = Vec::new();
    for e in events {
        match e.kind.as_str() {
            KIND => out.push(Again { sid: e.sid, at: e.at, boundary_at: None, after_s: None }),
            "boundary" => {
                let Some(a) = out.iter_mut().rev().find(|a| a.sid == e.sid) else { continue };
                if a.boundary_at.is_some() || e.at <= a.at {
                    continue;
                }
                a.boundary_at = Some(e.at);
                a.after_s = started_after(&e.detail, e.at, a.at);
            }
            _ => {}
        }
    }
    out
}

/// Seconds after `moved_at` that the oldest task of a `boundary` row
/// written at `at` started, when there is one and it started after.
#[cfg_attr(not(test), expect(dead_code, reason = "read only by `again`"))]
fn started_after(detail: &str, at: i64, moved_at: i64) -> Option<i64> {
    let field = |k: &str| detail.split(' ').find_map(|w| w.strip_prefix(k)?.strip_prefix('='));
    let tasks: u32 = field("tasks")?.parse().ok()?;
    let oldest: i64 = field("oldest_s")?.parse().ok()?;
    let after = at - oldest - moved_at;
    (tasks > 0 && after >= 0).then_some(after)
}

#[cfg(test)]
#[path = "alloc_interrupted_tests.rs"]
mod tests;
