//! Which panes the shell's queue holds right now, for code that is not
//! the queue's owner: a pane with a run in flight or queued is held,
//! and an automatic move does not start on it.
//!
//! Written by the one queue built `publishing_locks` (the shell's), on
//! every change; bounded by the panes that have runs.

use std::sync::{Mutex, PoisonError};

/// `(pane, unix seconds it has been held since)`.
static HELD: Mutex<Vec<(u64, i64)>> = Mutex::new(Vec::new());

/// The panes held now; one held before keeps its time.
pub(crate) fn publish(sids: impl Iterator<Item = u64>) {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let mut held = HELD.lock().unwrap_or_else(PoisonError::into_inner);
    let next: Vec<(u64, i64)> = sids.map(|sid| held.iter().find(|(s, _)| *s == sid).copied().unwrap_or((sid, now))).collect();
    *held = next;
}

/// Since when pane `sid` has been held; `None` when it is free.
pub(crate) fn held_since(sid: u64) -> Option<i64> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner).iter().find(|(s, _)| *s == sid).map(|(_, at)| *at)
}

/// The table is one per process: a test that writes it holds this
/// while it does, so tests run side by side do not overwrite each other.
#[cfg(test)]
pub(crate) fn exclusive() -> std::sync::MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_held_on_keeps_its_time_and_a_freed_one_is_gone() {
        let _table = exclusive();
        publish([3, 4].into_iter());
        let at = held_since(3).unwrap();
        publish([3].into_iter());
        assert_eq!(held_since(3), Some(at));
        assert_eq!(held_since(4), None);
        publish(std::iter::empty());
        assert_eq!(held_since(3), None);
    }
}
