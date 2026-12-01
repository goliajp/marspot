//! A cancel that reaches the shell after the count it was for ran out:
//! the move had already started.  The counts that ran out are kept
//! `KEEP_MS`, for a cancel then on its way to be known as late, and a
//! late cancel is shown on the pane's badge for as long.

use std::collections::HashMap;

use marspot_agent::switch::rules::Row;

pub(in crate::plugins) const KEEP_MS: u64 = 60_000;
/// One entry per pane in each map; more is never needed.
const CAP: usize = 128;

#[derive(Debug, Default)]
pub(in crate::plugins) struct Late {
    ran_out: HashMap<u64, (Row, u64)>,
    said: HashMap<u64, u64>,
}

fn put<V>(m: &mut HashMap<u64, V>, sid: u64, v: V) {
    if m.len() < CAP || m.contains_key(&sid) {
        m.insert(sid, v);
    }
}

impl Late {
    /// The count over `sid` ran out at `now_ms`: its move goes ahead.
    pub(in crate::plugins) fn ran_out(&mut self, sid: u64, row: Row, now_ms: u64) {
        self.prune(now_ms);
        put(&mut self.ran_out, sid, (row, now_ms));
    }

    /// A cancel over `sid` that found no count running: the row whose
    /// count had already run out, if one did lately.
    pub(in crate::plugins) fn cancelled(&mut self, sid: u64, now_ms: u64) -> Option<Row> {
        self.prune(now_ms);
        let (row, _) = self.ran_out.remove(&sid)?;
        put(&mut self.said, sid, now_ms);
        Some(row)
    }

    /// Whether the badge of `sid` says its cancel came too late.
    pub(in crate::plugins) fn showing(&self, sid: u64, now_ms: u64) -> bool {
        self.said.get(&sid).is_some_and(|at| now_ms < at + KEEP_MS)
    }

    pub(in crate::plugins) fn retain(&mut self, live: impl Fn(u64) -> bool) {
        self.ran_out.retain(|sid, _| live(*sid));
        self.said.retain(|sid, _| live(*sid));
    }

    fn prune(&mut self, now_ms: u64) {
        self.ran_out.retain(|_, (_, at)| now_ms < *at + KEEP_MS);
        self.said.retain(|_, at| now_ms < *at + KEEP_MS);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cancel_after_the_count_ran_out_is_late_and_shown_for_a_minute() {
        let mut l = Late::default();
        assert_eq!(l.cancelled(1, 1_000), None, "no count ran out: not late");
        l.ran_out(1, Row::A5, 1_000);
        assert_eq!(l.cancelled(2, 1_200), None, "another pane");
        assert_eq!(l.cancelled(1, 1_200), Some(Row::A5));
        assert_eq!(l.cancelled(1, 1_300), None, "said once");
        assert!(l.showing(1, 1_200 + KEEP_MS - 1) && !l.showing(1, 1_200 + KEEP_MS));
        l.ran_out(3, Row::A1, 0);
        assert_eq!(
            l.cancelled(3, KEEP_MS),
            None,
            "a cancel a minute on is not this count's"
        );
    }
}
