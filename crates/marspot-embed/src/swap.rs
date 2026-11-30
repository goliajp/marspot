//! Moving hosted sessions to a replaced `marspot-session`: each one,
//! once its agent waits for input and nothing was typed into it for a
//! while, is asked to exec the new image.  Its PTY, socket and link go
//! with it, so the agent keeps running.

use std::time::{Duration, Instant};

use crate::inner::{Inner, Table};
use crate::types::State;

/// How long after the last line typed into a session it may move.
fn quiet() -> Duration {
    std::env::var("MARSPOT_TEST_SWAP_QUIET_MS")
        .ok()
        .and_then(|v| v.parse().ok())
        .map_or(Duration::from_secs(60), Duration::from_millis)
}

/// The earliest moment an idle session not yet asked may be asked.
pub(crate) fn next_due(_inner: &Inner, t: &Table) -> Option<Instant> {
    let image = t.image?;
    t.sessions
        .values()
        .filter(|l| l.pid != 0 && l.control.is_some() && l.state == State::AwaitingInput && l.asked_image != Some(image))
        .map(|l| l.typed_at + quiet())
        .min()
}

/// Ask every session that may move now.  A session whose image is the
/// one it runs does nothing when asked.
pub(crate) fn ask_idle(inner: &Inner) {
    let mut t = inner.table();
    let Some(image) = t.image else { return };
    let now = Instant::now();
    for live in t.sessions.values_mut() {
        let due = live.pid != 0 && live.state == State::AwaitingInput && live.typed_at + quiet() <= now;
        if !due || live.asked_image == Some(image) {
            continue;
        }
        // asked once per image, answered or not: a session that cannot
        // be asked now is asked on the next image
        if let Some(c) = &live.control {
            let _ = crate::l3::ask_update(c);
        }
        live.asked_image = Some(image);
    }
}
