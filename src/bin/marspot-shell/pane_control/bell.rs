//! How a connection is told something it follows changed, and how much
//! may wait for it.
//!
//! A connection's replies go through a bounded channel: a connection
//! that stops reading (its caller stopped reading its writes) holds at
//! most `REPLIES` of them, and nobody who answers it ever waits, since
//! every send is a `try_send`.  A change is level-triggered: one ring
//! waiting is enough however many changes came, so a subscriber holds
//! at most one ring, whatever rings it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use marspot_chan::{Receiver, SyncSender};

use super::{Hub, Reply};

/// Replies a connection holds unread, at most: an answer per request
/// in flight and a report per wait, and a subscription's one ring.
pub(super) const REPLIES: usize = 64;

pub(super) type ReplyTx = SyncSender<Reply>;

pub(super) fn reply_channel() -> (ReplyTx, Receiver<Reply>) {
    marspot_chan::sync_channel(REPLIES)
}

/// Rings one connection, at most once until it looks.
#[derive(Clone)]
pub(super) struct Doorbell {
    tx: ReplyTx,
    waiting: Arc<AtomicBool>,
}

impl Doorbell {
    pub fn new(tx: ReplyTx, waiting: Arc<AtomicBool>) -> Doorbell {
        Doorbell { tx, waiting }
    }

    pub fn ring(&self) {
        if !self.waiting.swap(true, Ordering::AcqRel) && self.tx.try_send(Reply::Rang).is_err() {
            self.waiting.store(false, Ordering::Release);
        }
    }
}

impl Hub {
    /// Subscribe `bell` to the panes' changes; None past one per
    /// connection.
    pub(super) fn add_bell(&self, bell: Doorbell) -> Option<u64> {
        let mut b = self.bells.lock().unwrap_or_else(|p| p.into_inner());
        if b.1.len() >= self.config().connections {
            return None;
        }
        b.0 += 1;
        let id = b.0;
        b.1.push((id, bell));
        Some(id)
    }

    pub(super) fn remove_bell(&self, id: u64) {
        self.bells.lock().unwrap_or_else(|p| p.into_inner()).1.retain(|(i, _)| *i != id);
    }

    pub(super) fn ring_bells(&self) {
        for (_, bell) in &self.bells.lock().unwrap_or_else(|p| p.into_inner()).1 {
            bell.ring();
        }
    }
}
