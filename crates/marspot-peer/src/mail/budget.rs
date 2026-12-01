//! The bytes of messages the message process holds at once, across
//! every inbox it keeps (`forward`) and every pane address (`post`).
//! Each has a cap of its own too; this one bounds the sum.

use std::sync::atomic::{AtomicUsize, Ordering};

/// Bytes held in the whole process.
pub const MAX_HELD_BYTES: usize = 64 << 20;

pub struct Budget {
    used: AtomicUsize,
    cap: usize,
}

impl Budget {
    pub fn new(cap: usize) -> Budget {
        Budget { used: AtomicUsize::new(0), cap }
    }

    /// Take `n` bytes; false, taking nothing, when they do not fit.
    pub fn take(&self, n: usize) -> bool {
        self.used.try_update(Ordering::AcqRel, Ordering::Acquire, |u| u.checked_add(n).filter(|t| *t <= self.cap)).is_ok()
    }

    pub fn give(&self, n: usize) {
        self.used.fetch_sub(n, Ordering::AcqRel);
    }

    pub fn used(&self) -> usize {
        self.used.load(Ordering::Acquire)
    }
}

/// `default`, or the tests' value for `var` in milliseconds.
pub fn test_ms(var: &str, default: std::time::Duration) -> std::time::Duration {
    std::env::var(var).ok().and_then(|v| v.parse().ok()).map_or(default, std::time::Duration::from_millis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_up_to_the_cap() {
        let b = Budget::new(10);
        assert!(b.take(6) && !b.take(5) && b.take(4));
        b.give(6);
        assert_eq!(b.used(), 4);
    }
}
