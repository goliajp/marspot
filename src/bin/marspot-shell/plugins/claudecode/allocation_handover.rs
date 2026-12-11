//! The switches a scan hands the main thread that the daily budget
//! counts before their `moved` line is read.
//!
//! A scan's view carries the resting moves today's rule decided and its
//! result the planner's orders; the main thread acts on the newest result
//! it drains, makes some of them, writes a `moved` line for each it makes
//! and says which scan it acted on (`swept`).  Until then a handed-over
//! switch holds one of the day's slots, one per pane; once the main thread
//! has acted on its scan, its `moved` line counts it if it was made, and a
//! switch held back (a busy pane, someone at the pane, a target refusing
//! it) or never looked at (an older result the main thread skipped) holds
//! nothing.  A decision is not handed over until its scan ends: within a
//! scan it holds nothing, so a decision held back for hours never keeps
//! another pane from the day's last slot.
//!
//! Since several panes may be decided onto the day's last slot, and the
//! planner's orders read the same count, a scan also hands over the
//! switches the day's caps leave the pass that acts on it (`DayLeft`),
//! counting what earlier scans handed over; that pass makes every switch
//! out of it.

use marspot_term::id_hash::IdMap;
use std::sync::atomic::{AtomicU64, Ordering};

use marspot_agent::sched::drive::day::DayLeft;

/// The last scan whose result the main thread acted on.  A new worker
/// numbering its scans from one again under an older mark only lets what
/// it hands over hold nothing sooner.
static SWEPT: AtomicU64 = AtomicU64::new(0);

/// The main thread acted on scan `scan`'s result: every `moved` line of
/// it is written.
pub(super) fn swept(scan: u64) {
    SWEPT.fetch_max(scan, Ordering::Release);
}

/// The last scan the main thread acted on.
pub(super) fn last_swept() -> u64 {
    SWEPT.load(Ordering::Acquire)
}

/// Switches handed over and not yet answered, by pane, with the scan
/// that handed each.
#[derive(Debug, Default)]
pub(super) struct Handover {
    pending: IdMap<u64, u64>,
    scan: u64,
}

impl Handover {
    /// How many switches the day's budget counts as on their way.
    pub(super) fn len(&self) -> usize {
        self.pending.len()
    }

    /// The scan that ends now hands over `sids`' switches; returns its
    /// number, for the main thread to say when it has acted on it.
    pub(super) fn hand(&mut self, sids: impl IntoIterator<Item = u64>) -> u64 {
        self.scan += 1;
        for sid in sids {
            self.pending.insert(sid, self.scan);
        }
        self.scan
    }

    /// Pane `sid`'s `moved` line was read: it is counted as made.
    pub(super) fn made(&mut self, sid: u64) {
        self.pending.remove(&sid);
    }

    /// The main thread has acted on every scan up to `swept`: what those
    /// handed over and it did not make holds nothing.
    pub(super) fn settle(&mut self, swept: u64) {
        self.pending.retain(|_, scan| *scan > swept);
    }

    pub(super) fn clear(&mut self) {
        self.pending.clear();
    }
}

impl super::allocation_adapter::Allocation {
    /// The scan ends: live, the resting moves of its view and the
    /// planner's orders are handed to the main thread.  Returns the scan's
    /// number and the switches the day's caps leave the pass that acts on
    /// it, the fleet's cap being `fleet_cap`.
    pub(super) fn hand_over(&mut self, view: Option<&super::allocation_view::View>, orders: &[super::allocation_exec::Order], fleet_cap: usize) -> (u64, DayLeft) {
        // what earlier scans handed over still counts: the main thread may
        // be acting on one of them now
        let left = DayLeft::at(fleet_cap, crate::plugins::allocation::waste::PARAMS.per_day, self.day_moves.len() + self.day_pending.len());
        let counted = |why: &crate::plugins::allocation::replay::Why| marspot_agent::sched::drive::clock::counts_today(why.word());
        let rest = view.into_iter().flat_map(|v| v.rest.iter()).filter(|(_, (_, why, _))| counted(why)).map(|(sid, _)| *sid);
        let sids: Vec<u64> = if self.live { rest.chain(orders.iter().filter(|o| !o.exempt).map(|o| o.sid)).collect() } else { Vec::new() };
        (self.day_pending.hand(sids), left)
    }
}

#[cfg(test)]
#[path = "allocation_handover_tests.rs"]
mod tests;
