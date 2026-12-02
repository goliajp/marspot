//! The connections in their handshake.  From accept (or a relayed join)
//! to the end of its handshake a peer is unauthenticated: it holds no
//! device slot, only a few such peers are taken at once, and each has
//! one deadline for all of it, refusal and linger included, after which
//! every read on its carrier fails.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

pub struct Handshakes {
    taken: AtomicUsize,
    max: usize,
    within: Duration,
}

/// One place among the handshakes, given back when dropped.
pub struct Slot {
    of: Arc<Handshakes>,
    /// When the handshake must be over.
    pub deadline: Instant,
}

impl Handshakes {
    pub fn new(max: usize, within: Duration) -> Arc<Handshakes> {
        Arc::new(Handshakes { taken: AtomicUsize::new(0), max, within })
    }

    /// A place, or None when `max` are taken.
    pub fn enter(self: &Arc<Self>) -> Option<Slot> {
        if self.taken.fetch_add(1, Ordering::AcqRel) >= self.max {
            self.taken.fetch_sub(1, Ordering::AcqRel);
            return None;
        }
        Some(Slot { of: Arc::clone(self), deadline: Instant::now() + self.within })
    }

    pub fn taken(&self) -> usize {
        self.taken.load(Ordering::Acquire)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.of.taken.fetch_sub(1, Ordering::AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_max_places_are_taken_and_a_dropped_one_is_given_back() {
        let h = Handshakes::new(2, Duration::from_secs(8));
        let t = Instant::now();
        let (a, b) = (h.enter().unwrap(), h.enter().unwrap());
        assert!(h.enter().is_none(), "a third while two are taken");
        assert_eq!(h.taken(), 2, "a refused place is not counted");
        assert!(a.deadline >= t + Duration::from_secs(8) && a.deadline <= Instant::now() + Duration::from_secs(8));
        drop(a);
        let c = h.enter().expect("the dropped place is free again");
        drop((b, c));
        assert_eq!(h.taken(), 0);
    }
}
