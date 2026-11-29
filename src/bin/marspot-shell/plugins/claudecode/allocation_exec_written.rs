//! The dry-run records of the last day, so that each is written and
//! counted once, across a restart too.
//!
//! A record is keyed on its fact kind, its pane and its pair of accounts
//! (from, to; a wait has from = to) within a day: a second committed
//! switch for the same pane and pair inside that day is the same record.
//! The set is filled once, from the last day of the event log, on the
//! first scan after a start, and never read from the log again.

use std::collections::VecDeque;

use super::super::allocation_adapter::Allocation;
use super::DAY_S;

/// Pane, from, to, fact kind.
pub(super) type Key = (u64, u8, u8, &'static str);

/// Records kept at most.  More distinct records than this in one day
/// forget the oldest, which may then be written and counted again.
const CAP: usize = 512;

const KINDS: [&str; 4] = ["would_switch", "would_notify", "would_cancel", "would_wait"];

#[derive(Default)]
pub(super) struct Written {
    /// Oldest first, with when each was written.
    keys: VecDeque<(Key, i64)>,
    seeded: bool,
}

impl Written {
    /// The records of the day before `now` in the event log, once.
    pub(super) fn seed(&mut self, a: &Allocation, now: i64) {
        if self.seeded {
            return;
        }
        self.seeded = true;
        for e in a.events.read_since(now - DAY_S, now) {
            let Some(kind) = KINDS.into_iter().find(|k| *k == e.kind) else { continue };
            let Some(from) = e.profile else { continue };
            let to = if kind == "would_wait" { Some(from) } else { e.detail.strip_prefix("to=P").and_then(|r| r.split(' ').next()?.parse().ok()) };
            if let Some(to) = to {
                self.note((e.sid, from, to, kind), e.at);
            }
        }
    }

    /// When `key` was written within the day before `now`; a key not
    /// written is noted as written at `now`.
    pub(super) fn check(&mut self, key: Key, now: i64) -> Option<i64> {
        while self.keys.front().is_some_and(|(_, at)| now - at >= DAY_S) {
            self.keys.pop_front();
        }
        if let Some((_, at)) = self.keys.iter().find(|(k, _)| *k == key) {
            return Some(*at);
        }
        self.note(key, now);
        None
    }

    fn note(&mut self, key: Key, at: i64) {
        if self.keys.len() >= CAP {
            self.keys.pop_front();
        }
        self.keys.push_back((key, at));
    }
}
