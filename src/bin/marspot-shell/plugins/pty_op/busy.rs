//! Which panes a sequence of marspot's own drives right now, as the
//! shell tells the core: `PaneBusy` while one does, `PaneFree` when it
//! ends.  The core drops the person's input for a busy pane and draws a
//! card over it; see the core's `pane_busy`.
//!
//! Declared from wherever a sequence runs (a scripted run on the main
//! loop, a helper's start on a thread of its own) into one table, which
//! the main loop moves into its per-pane declarations each pass.  One
//! entry per pane, the latest, so the table is as big as the number of
//! panes and no bigger.

use marspot_term::id_hash::IdMap;
#[cfg(not(test))]
use std::sync::Mutex;

use marspot::shell_proto::{PaneBusy, PaneFree};

#[path = "countdown.rs"]
pub mod countdown;

/// What the core is told of one pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BusyDecl {
    Busy(PaneBusy),
    Free(PaneFree),
}

type Pending = Option<IdMap<u64, BusyDecl>>;

#[cfg(not(test))]
static PENDING: Mutex<Pending> = Mutex::new(None);

#[cfg(not(test))]
fn with_pending<R>(f: impl FnOnce(&mut Pending) -> R) -> R {
    f(&mut PENDING.lock().unwrap())
}

// tests run side by side on one process's threads, each on its own fake
// pane 1 and driving its runs on its own thread: one table per thread
#[cfg(test)]
thread_local! {
    static PENDING: std::cell::RefCell<Pending> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
fn with_pending<R>(f: impl FnOnce(&mut Pending) -> R) -> R {
    PENDING.with_borrow_mut(f)
}

/// Say what pane `sid` is; replaces what was said of it and not yet
/// taken.
pub fn declare(sid: u64, decl: BusyDecl) {
    with_pending(|p| p.get_or_insert_with(Default::default).insert(sid, decl));
}

/// Everything declared since the last call, emptied.
pub fn take() -> Vec<(u64, BusyDecl)> {
    with_pending(|p| p.as_mut().map_or_else(Vec::new, |m| m.drain().collect()))
}

/// Wall clock in milliseconds: the core reads the same clock.
pub fn now_ms(at: std::time::SystemTime) -> u64 {
    at.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use marspot::shell_proto::BusyEnd;

    /// Tests run side by side on the threads of one process, every one
    /// on its fake pane 1: what one declares, another does not take.
    #[test]
    fn a_declaration_is_not_taken_by_another_test_thread() {
        use std::sync::{Arc, Barrier};
        let both = Arc::new(Barrier::new(2));
        let other = {
            let both = Arc::clone(&both);
            std::thread::spawn(move || {
                both.wait();
                let took = take();
                both.wait();
                took
            })
        };
        declare(1, BusyDecl::Free(PaneFree { end: BusyEnd::Done, step: 0, detail: "mine".into() }));
        both.wait();
        both.wait();
        let theirs = other.join().unwrap();
        assert!(theirs.is_empty(), "another thread took {theirs:?}");
        assert_eq!(take().len(), 1);
    }
}
