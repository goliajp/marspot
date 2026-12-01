//! Countdowns over panes before an unasked account move, as the shell
//! tells the core (`PaneCountdown`, `PaneCountdownEnd`), and what the
//! core says back (`CountdownCancel`, `CountdownShown`).
//!
//! Declared from the plugin that moves the pane into one table, which
//! the main loop moves into its per-pane declarations each pass, as a
//! lock's card is.  What the core says back waits in two short queues
//! until the plugin's next pass takes it.  Each is bounded: one entry
//! per pane in the table, `QUEUE_CAP` in a queue, the oldest dropped.

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use marspot::shell_proto::{CancelBy, CountdownEnd, PaneCountdown};

/// What the core is told of one pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CountdownDecl {
    Count(PaneCountdown),
    End(CountdownEnd),
}

const QUEUE_CAP: usize = 64;

static PENDING: Mutex<Option<HashMap<u64, CountdownDecl>>> = Mutex::new(None);
static CANCELS: Mutex<VecDeque<(u64, CancelBy)>> = Mutex::new(VecDeque::new());
static SHOWN: Mutex<VecDeque<(u64, u64)>> = Mutex::new(VecDeque::new());

/// Say what pane `sid` shows; replaces what was said and not yet taken.
pub fn declare(sid: u64, decl: CountdownDecl) {
    PENDING.lock().unwrap().get_or_insert_with(HashMap::new).insert(sid, decl);
}

/// Everything declared since the last call, emptied.
pub fn take() -> Vec<(u64, CountdownDecl)> {
    PENDING.lock().unwrap().as_mut().map_or_else(Vec::new, |m| m.drain().collect())
}

fn push<T>(q: &Mutex<VecDeque<T>>, v: T) {
    let mut q = q.lock().unwrap();
    if q.len() == QUEUE_CAP {
        q.pop_front();
    }
    q.push_back(v);
}

/// The core says the person cancelled the count over `sid`.
pub fn cancelled(sid: u64, by: CancelBy) {
    push(&CANCELS, (sid, by));
}

/// The core says it drew the count over `sid` that started at `started_ms`.
pub fn shown(sid: u64, started_ms: u64) {
    push(&SHOWN, (sid, started_ms));
}

/// Out of `q`, oldest first, the entries of the panes `ours` names:
/// each plugin takes the answers about its own panes.
fn take_of<T>(q: &Mutex<VecDeque<(u64, T)>>, ours: impl Fn(u64) -> bool) -> Vec<(u64, T)> {
    let mut q = q.lock().unwrap();
    let (mine, rest): (VecDeque<_>, VecDeque<_>) = q.drain(..).partition(|(sid, _)| ours(*sid));
    *q = rest;
    mine.into()
}

/// The cancels over the panes `ours` names since the last call.
pub fn take_cancels(ours: impl Fn(u64) -> bool) -> Vec<(u64, CancelBy)> {
    take_of(&CANCELS, ours)
}

/// The counts drawn over the panes `ours` names since the last call.
pub fn take_shown(ours: impl Fn(u64) -> bool) -> Vec<(u64, u64)> {
    take_of(&SHOWN, ours)
}
