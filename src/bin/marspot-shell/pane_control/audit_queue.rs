//! The audit writer's queue.  Entries are bounded: one that does not fit
//! is counted, never waited for.  A flush always fits, so asking for one
//! never waits on a full queue; it is answered once the writer has
//! written every entry queued before it.

use std::collections::VecDeque;
use std::sync::mpsc::SyncSender;
use std::sync::{Condvar, Mutex, MutexGuard};
use std::time::Instant;

use super::super::audit::Rec;

const QUEUE: usize = 1024;

pub(super) enum Event {
    Rec(Rec),
    Refused { caller: String, code: &'static str, op: &'static str, pane: String, at_ms: u64 },
    /// A line of its own, written as it comes: one per process `proc.stop` signalled.
    Line(String),
    /// Write out everything held, then answer.
    Flush(SyncSender<()>),
}

#[derive(Default)]
struct State {
    events: VecDeque<Event>,
    /// Entries in `events`; flushes are not counted.
    queued: usize,
    /// Entries the writer took and has not written yet: held to merge, or
    /// being written.
    taken: usize,
    /// Every sender is gone.
    closed: bool,
    /// The writer thread ended (or never started): nothing will answer.
    gone: bool,
}

#[derive(Default)]
pub(super) struct Queue {
    st: Mutex<State>,
    cv: Condvar,
}

pub(super) enum Next {
    Event(Event),
    /// The deadline the writer gave came first.
    Due,
    /// Every sender is gone and nothing is left.
    Closed,
}

impl Queue {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Queue `e`; false when it is an entry and the queue is full, or when
    /// no writer will take it.
    pub fn push(&self, e: Event) -> bool {
        let mut st = self.lock();
        if st.gone {
            return false;
        }
        if !matches!(e, Event::Flush(_)) {
            if st.queued >= QUEUE {
                return false;
            }
            st.queued += 1;
        }
        st.events.push_back(e);
        self.cv.notify_one();
        true
    }

    /// The next event, waiting until `until` at most when given.
    pub fn next(&self, until: Option<Instant>) -> Next {
        let mut st = self.lock();
        loop {
            if let Some(e) = st.events.pop_front() {
                if !matches!(e, Event::Flush(_)) {
                    st.queued -= 1;
                    st.taken += 1;
                }
                return Next::Event(e);
            }
            if st.closed {
                return Next::Closed;
            }
            st = match until {
                None => self.cv.wait(st).unwrap_or_else(|p| p.into_inner()),
                Some(at) => {
                    let now = Instant::now();
                    if now >= at {
                        return Next::Due;
                    }
                    self.cv.wait_timeout(st, at - now).unwrap_or_else(|p| p.into_inner()).0
                }
            };
        }
    }

    /// What the writer holds unwritten now, every taken entry before it
    /// being in the file.
    pub fn holding(&self, n: usize) {
        self.lock().taken = n;
    }

    /// Entries sent and not yet in the file.
    pub fn outstanding(&self) -> usize {
        let st = self.lock();
        st.queued + st.taken
    }

    pub fn close(&self) {
        self.lock().closed = true;
        self.cv.notify_all();
    }

    /// The writer is gone: drop what waits, so every flush is answered
    /// (by its sender going) instead of waiting for nobody.
    pub fn writer_gone(&self) {
        let mut st = self.lock();
        st.gone = true;
        st.events.clear();
    }
}
