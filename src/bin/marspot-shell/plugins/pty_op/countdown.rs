//! Countdowns over panes before an unasked account move, as the shell
//! tells the core (`PaneCountdown`, `PaneCountdownEnd`), and what the
//! core says back (`CountdownCancel`, `CountdownShown`).
//!
//! Declared from the plugin that moves the pane into one table, which
//! the main loop moves into its per-pane declarations each pass, as a
//! lock's card is.  What the core says back waits in two short queues
//! until the plugin's next pass takes it.  Each is bounded: one entry
//! per pane in the table, `QUEUE_CAP` in a queue, the oldest dropped,
//! and an answer no plugin took within `ANSWER_TTL` is dropped.

use marspot_term::id_hash::IdMap;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use marspot::shell_proto::{CancelBy, CountdownEnd, PaneCountdown};

/// What the core is told of one pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CountdownDecl {
    Count(PaneCountdown),
    End(CountdownEnd),
}

const QUEUE_CAP: usize = 64;

/// An answer about a pane no plugin claims (it closed, or its agent
/// went) is not kept: a later pane with the same sid would read it as
/// its own.  Plugins take answers every pass, a few seconds apart.
const ANSWER_TTL: Duration = Duration::from_secs(60);

type Queue<T> = Mutex<VecDeque<(Instant, u64, T)>>;

static PENDING: Mutex<Option<IdMap<u64, CountdownDecl>>> = Mutex::new(None);
static CANCELS: Queue<CancelBy> = Mutex::new(VecDeque::new());
static SHOWN: Queue<u64> = Mutex::new(VecDeque::new());

/// Say what pane `sid` shows; replaces what was said and not yet taken.
pub fn declare(sid: u64, decl: CountdownDecl) {
    PENDING.lock().unwrap().get_or_insert_with(Default::default).insert(sid, decl);
}

/// Everything declared since the last call, emptied.
pub fn take() -> Vec<(u64, CountdownDecl)> {
    PENDING.lock().unwrap().as_mut().map_or_else(Vec::new, |m| m.drain().collect())
}

fn push<T>(q: &Queue<T>, now: Instant, sid: u64, v: T) {
    let mut q = q.lock().unwrap();
    if q.len() == QUEUE_CAP {
        q.pop_front();
    }
    q.push_back((now, sid, v));
}

/// The core says the person cancelled the count over `sid`.
pub fn cancelled(sid: u64, by: CancelBy) {
    push(&CANCELS, Instant::now(), sid, by);
}

/// The core says it drew the count over `sid` that started at `started_ms`.
pub fn shown(sid: u64, started_ms: u64) {
    push(&SHOWN, Instant::now(), sid, started_ms);
}

/// Out of `q`, oldest first, the entries of the panes `ours` names:
/// each plugin takes the answers about its own panes.  Entries older
/// than `ANSWER_TTL` at `now` go unread.
fn take_of<T>(q: &Queue<T>, now: Instant, ours: impl Fn(u64) -> bool) -> Vec<(u64, T)> {
    let mut q = q.lock().unwrap();
    q.retain(|(at, _, _)| now.saturating_duration_since(*at) < ANSWER_TTL);
    let (mine, rest): (VecDeque<_>, VecDeque<_>) = q.drain(..).partition(|(_, sid, _)| ours(*sid));
    *q = rest;
    mine.into_iter().map(|(_, sid, v)| (sid, v)).collect()
}

/// The cancels over the panes `ours` names since the last call.
pub fn take_cancels(ours: impl Fn(u64) -> bool) -> Vec<(u64, CancelBy)> {
    take_of(&CANCELS, Instant::now(), ours)
}

/// The counts drawn over the panes `ours` names since the last call.
pub fn take_shown(ours: impl Fn(u64) -> bool) -> Vec<(u64, u64)> {
    take_of(&SHOWN, Instant::now(), ours)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_nobody_claims_expires_and_is_not_read_by_a_later_pane() {
        let q: Queue<u64> = Mutex::new(VecDeque::new());
        let t0 = Instant::now();
        push(&q, t0, 7, 1);
        push(&q, t0, 8, 2);
        // no plugin owns pane 7 now; pane 8's owner takes its answer
        assert_eq!(take_of(&q, t0 + Duration::from_secs(1), |sid| sid == 8), [(8, 2)]);
        assert_eq!(q.lock().unwrap().len(), 1, "pane 7's answer waits for a while");
        push(&q, t0 + ANSWER_TTL, 9, 3);
        // a new pane 7 a minute later does not read the old answer
        assert_eq!(take_of(&q, t0 + ANSWER_TTL, |sid| sid == 7), []);
        assert_eq!(take_of(&q, t0 + ANSWER_TTL, |sid| sid == 9), [(9, 3)]);
        assert!(q.lock().unwrap().is_empty());
    }
}
