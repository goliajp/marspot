//! How long a failed hand-over waits before the next.

use super::event::Ms;
use super::machine::{MINUTE, SECOND};

/// The first retry after a failed hand-over; each next one doubles.
const RETRY_FIRST: Ms = 2 * SECOND;
const RETRY_CAP: Ms = 5 * MINUTE;

pub(super) fn backoff(failures: u32) -> Ms {
    RETRY_FIRST.saturating_mul(1 << failures.saturating_sub(1).min(20)).min(RETRY_CAP)
}
