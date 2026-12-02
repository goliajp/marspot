//! Which panes are known to be closed.
//!
//! A scan lists the panes it saw.  One missing from a scan is not yet
//! closed: after the shell restarts, panes come back as they reattach,
//! and a fact about a pane dropped then is lost for good.  A pane is
//! taken as closed once no scan has seen it for `CLOSED_AFTER_S`.

use marspot_term::id_hash::IdMap;

pub(super) const CLOSED_AFTER_S: i64 = 600;

/// Since when each pane a fact is kept for has gone unseen.  Bounded by
/// those panes: a pane seen again, or no longer kept, is forgotten.
#[derive(Debug, Default)]
pub(super) struct Missing {
    since: IdMap<u64, i64>,
}

impl Missing {
    /// One scan at `now` that saw `seen`; `kept`: every pane a fact is
    /// kept for.
    pub(super) fn pass(&mut self, kept: impl Iterator<Item = u64>, seen: &[u64], now: i64) {
        let next = kept.filter(|sid| !seen.contains(sid)).map(|sid| (sid, self.since.get(&sid).copied().unwrap_or(now))).collect();
        self.since = next;
    }

    pub(super) fn closed(&self, sid: u64, now: i64) -> bool {
        self.since.get(&sid).is_some_and(|t| now - t >= CLOSED_AFTER_S)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_missing_from_a_scan_is_closed_only_after_a_while() {
        let mut m = Missing::default();
        m.pass([1, 2].into_iter(), &[1], 100);
        assert!(!m.closed(2, 100), "one scan without it");
        m.pass([1, 2].into_iter(), &[1], 100 + CLOSED_AFTER_S - 1);
        assert!(!m.closed(2, 100 + CLOSED_AFTER_S - 1));
        // seen again: it starts over
        m.pass([1, 2].into_iter(), &[1, 2], 100 + CLOSED_AFTER_S);
        m.pass([1, 2].into_iter(), &[1], 200 + CLOSED_AFTER_S);
        assert!(!m.closed(2, 200 + CLOSED_AFTER_S));
        m.pass([1, 2].into_iter(), &[1], 200 + 2 * CLOSED_AFTER_S);
        assert!(m.closed(2, 200 + 2 * CLOSED_AFTER_S) && !m.closed(1, 200 + 2 * CLOSED_AFTER_S));
    }
}
