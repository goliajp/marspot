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

static PENDING: Mutex<Option<IdMap<u64, BusyDecl>>> = Mutex::new(None);

/// Say what pane `sid` is; replaces what was said of it and not yet
/// taken.
pub fn declare(sid: u64, decl: BusyDecl) {
    PENDING.lock().unwrap().get_or_insert_with(Default::default).insert(sid, decl);
}

/// Everything declared since the last call, emptied.
pub fn take() -> Vec<(u64, BusyDecl)> {
    let mut pending = PENDING.lock().unwrap();
    pending.as_mut().map_or_else(Vec::new, |m| m.drain().collect())
}

/// Wall clock in milliseconds: the core reads the same clock.
pub fn now_ms(at: std::time::SystemTime) -> u64 {
    at.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}
