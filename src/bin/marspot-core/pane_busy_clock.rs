//! The two clocks a pane lock is read on: the wall clock the shell
//! stamps a stretch with, and the monotonic one its deadline is kept on.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use marspot::shell_proto::PaneBusy;

/// Both clocks at one moment: the wall clock is what the shell's
/// `started_ms` is on, the monotonic one is what deadlines are on.
#[derive(Clone, Copy)]
pub(crate) struct Now {
    pub(crate) wall: u64,
    pub(crate) at: Instant,
}

impl Now {
    pub(crate) fn get() -> Self {
        Self { wall: now_ms(), at: Instant::now() }
    }
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// What is left of `b`'s bound at `now`, as a monotonic deadline: at
/// most `bound_ms` from now, at least now.
pub(super) fn deadline(b: &PaneBusy, now: Now) -> Instant {
    let until = b.started_ms.saturating_add(b.bound_ms as u64);
    now.at + Duration::from_millis(until.saturating_sub(now.wall).min(b.bound_ms as u64))
}
