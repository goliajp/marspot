//! marspot-chan: the `std::sync::mpsc` API with a small machine-code
//! footprint per message type.
//!
//! The standard channel picks one of three implementations at run time
//! (list, array, rendezvous) and every message type instantiates all
//! three, several kilobytes each.  Here a channel is a `VecDeque` behind
//! a mutex with two condition variables, one the receiver waits on and
//! one a sender of a full bounded channel waits on.  The behaviour the
//! callers see is the standard one: FIFO order, queued messages still
//! received after the last sender is gone, queued messages dropped with
//! the receiver, the same error types.  Bounded channels need a bound
//! of at least one (no rendezvous channel).
//!
//! Every operation takes the mutex.  The per-byte paths, and the
//! per-frame paths of core and session, stay on the standard channel.
//! One per-frame path uses this one: the shell's inbox from the core,
//! a few messages a frame (a `SurfaceReady` per window and whatever
//! else the core sent), pushed by one reader thread and drained by the
//! main thread.  There a lock is held for one push or one pop and is
//! contended only when the two meet; the queue keeps its capacity, so a
//! channel at its usual depth allocates nothing per message; and what
//! the channel costs is inside the inbox-to-present latency the bench
//! gates.  A path with many messages a frame, or many threads on one
//! channel, should not use it.
//!
//! As with the standard channel, a `Receiver` moves between threads but
//! is not shared between them: it is `Send` and not `Sync`, so two
//! threads cannot wait on one receiver at once.
//!
//! ```compile_fail
//! fn shared<T: Sync>(_: &T) {}
//! let (_tx, rx) = marspot_chan::channel::<u8>();
//! shared(&rx);
//! ```

use std::cell::Cell;
use std::collections::VecDeque;
use std::fmt;
use std::marker::PhantomData;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

pub use std::sync::mpsc::{RecvError, RecvTimeoutError, SendError, TryRecvError, TrySendError};

struct State<T> {
    queue: VecDeque<T>,
    /// `usize::MAX` for an unbounded channel
    bound: usize,
    senders: usize,
    receiver: bool,
}

struct Shared<T> {
    state: Mutex<State<T>>,
    /// the receiver waits here for a message or the last sender's drop
    ready: Condvar,
    /// senders of a full bounded channel wait here
    space: Condvar,
}

impl<T> Shared<T> {
    fn new(bound: usize) -> Arc<Self> {
        Arc::new(Shared {
            state: Mutex::new(State { queue: VecDeque::new(), bound, senders: 1, receiver: true }),
            ready: Condvar::new(),
            space: Condvar::new(),
        })
    }

    // no code runs under the lock that can panic short of an allocation
    // failure, which aborts, so a poisoned lock holds consistent state
    fn lock(&self) -> MutexGuard<'_, State<T>> {
        match self.state.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        }
    }

    fn add_sender(self: &Arc<Self>) -> Arc<Self> {
        self.lock().senders += 1;
        Arc::clone(self)
    }

    fn drop_sender(&self) {
        let mut st = self.lock();
        st.senders -= 1;
        if st.senders == 0 {
            drop(st);
            self.ready.notify_one();
        }
    }

    #[inline(never)]
    fn push(&self, msg: T, block: bool) -> Result<(), TrySendError<T>> {
        let mut st = self.lock();
        loop {
            if !st.receiver {
                return Err(TrySendError::Disconnected(msg));
            }
            if st.queue.len() < st.bound {
                break;
            }
            if !block {
                return Err(TrySendError::Full(msg));
            }
            st = match self.space.wait(st) {
                Ok(g) => g,
                Err(e) => e.into_inner(),
            };
        }
        st.queue.push_back(msg);
        drop(st);
        self.ready.notify_one();
        Ok(())
    }

    /// `None` as deadline waits without a limit; `Some(None)` never waits
    #[inline(never)]
    fn pop(&self, deadline: Option<Option<Instant>>) -> Result<T, RecvTimeoutError> {
        let mut st = self.lock();
        loop {
            if let Some(msg) = st.queue.pop_front() {
                let bounded = st.bound != usize::MAX;
                drop(st);
                if bounded {
                    self.space.notify_one();
                }
                return Ok(msg);
            }
            if st.senders == 0 {
                return Err(RecvTimeoutError::Disconnected);
            }
            st = match deadline {
                None => match self.ready.wait(st) {
                    Ok(g) => g,
                    Err(e) => e.into_inner(),
                },
                Some(Some(at)) => {
                    let now = Instant::now();
                    if now >= at {
                        return Err(RecvTimeoutError::Timeout);
                    }
                    match self.ready.wait_timeout(st, at - now) {
                        Ok((g, _)) => g,
                        Err(e) => e.into_inner().0,
                    }
                }
                Some(None) => return Err(RecvTimeoutError::Timeout),
            };
        }
    }

    fn drop_receiver(&self) {
        let mut st = self.lock();
        st.receiver = false;
        let queued = std::mem::take(&mut st.queue);
        drop(st);
        self.space.notify_all();
        drop(queued);
    }
}

/// `std::sync::mpsc::channel`
pub fn channel<T>() -> (Sender<T>, Receiver<T>) {
    let shared = Shared::new(usize::MAX);
    (Sender { shared: Arc::clone(&shared) }, Receiver::new(shared))
}

/// `std::sync::mpsc::sync_channel`; `bound` is at least one
pub fn sync_channel<T>(bound: usize) -> (SyncSender<T>, Receiver<T>) {
    assert!(bound > 0, "marspot-chan has no rendezvous channel");
    let shared = Shared::new(bound);
    (SyncSender { shared: Arc::clone(&shared) }, Receiver::new(shared))
}

pub struct Sender<T> {
    shared: Arc<Shared<T>>,
}

impl<T> Sender<T> {
    pub fn send(&self, msg: T) -> Result<(), SendError<T>> {
        self.shared.push(msg, false).map_err(|e| match e {
            TrySendError::Full(m) | TrySendError::Disconnected(m) => SendError(m),
        })
    }
}

impl<T> Clone for Sender<T> {
    fn clone(&self) -> Self {
        Sender { shared: self.shared.add_sender() }
    }
}

impl<T> Drop for Sender<T> {
    fn drop(&mut self) {
        self.shared.drop_sender();
    }
}

impl<T> fmt::Debug for Sender<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Sender { .. }")
    }
}

pub struct SyncSender<T> {
    shared: Arc<Shared<T>>,
}

impl<T> SyncSender<T> {
    pub fn send(&self, msg: T) -> Result<(), SendError<T>> {
        self.shared.push(msg, true).map_err(|e| match e {
            TrySendError::Full(m) | TrySendError::Disconnected(m) => SendError(m),
        })
    }

    pub fn try_send(&self, msg: T) -> Result<(), TrySendError<T>> {
        self.shared.push(msg, false)
    }
}

impl<T> Clone for SyncSender<T> {
    fn clone(&self) -> Self {
        SyncSender { shared: self.shared.add_sender() }
    }
}

impl<T> Drop for SyncSender<T> {
    fn drop(&mut self) {
        self.shared.drop_sender();
    }
}

impl<T> fmt::Debug for SyncSender<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SyncSender { .. }")
    }
}

pub struct Receiver<T> {
    shared: Arc<Shared<T>>,
    // the shared state alone would make it Sync; std's is not
    _not_sync: PhantomData<Cell<()>>,
}

impl<T> Receiver<T> {
    fn new(shared: Arc<Shared<T>>) -> Self {
        Receiver { shared, _not_sync: PhantomData }
    }

    pub fn recv(&self) -> Result<T, RecvError> {
        self.shared.pop(None).map_err(|_| RecvError)
    }

    pub fn try_recv(&self) -> Result<T, TryRecvError> {
        self.shared.pop(Some(None)).map_err(|e| match e {
            RecvTimeoutError::Timeout => TryRecvError::Empty,
            RecvTimeoutError::Disconnected => TryRecvError::Disconnected,
        })
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Result<T, RecvTimeoutError> {
        match Instant::now().checked_add(timeout) {
            Some(at) => self.shared.pop(Some(Some(at))),
            // a deadline past what Instant holds is no deadline
            None => self.shared.pop(None).map_err(|_| RecvTimeoutError::Disconnected),
        }
    }

    pub fn iter(&self) -> Iter<'_, T> {
        Iter { rx: self }
    }

    pub fn try_iter(&self) -> TryIter<'_, T> {
        TryIter { rx: self }
    }
}

impl<T> Drop for Receiver<T> {
    fn drop(&mut self) {
        self.shared.drop_receiver();
    }
}

impl<T> fmt::Debug for Receiver<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Receiver { .. }")
    }
}

pub struct Iter<'a, T> {
    rx: &'a Receiver<T>,
}

impl<T> Iterator for Iter<'_, T> {
    type Item = T;
    fn next(&mut self) -> Option<T> {
        self.rx.recv().ok()
    }
}

pub struct TryIter<'a, T> {
    rx: &'a Receiver<T>,
}

impl<T> Iterator for TryIter<'_, T> {
    type Item = T;
    fn next(&mut self) -> Option<T> {
        self.rx.try_recv().ok()
    }
}

pub struct IntoIter<T> {
    rx: Receiver<T>,
}

impl<T> Iterator for IntoIter<T> {
    type Item = T;
    fn next(&mut self) -> Option<T> {
        self.rx.recv().ok()
    }
}

impl<'a, T> IntoIterator for &'a Receiver<T> {
    type Item = T;
    type IntoIter = Iter<'a, T>;
    fn into_iter(self) -> Iter<'a, T> {
        self.iter()
    }
}

impl<T> IntoIterator for Receiver<T> {
    type Item = T;
    type IntoIter = IntoIter<T>;
    fn into_iter(self) -> IntoIter<T> {
        IntoIter { rx: self }
    }
}

#[cfg(test)]
mod tests;
