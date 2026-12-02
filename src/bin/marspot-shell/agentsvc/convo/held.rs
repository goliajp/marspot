//! One session's conversation as the service holds it: the newest
//! messages in a bounded ring, each with the change number it last
//! changed at, and how far the record has been read.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

use marspot_agent::types::convo::{CallStatus, ConvoCaps, ConvoFold, ConvoMsg, ConvoSink};

use super::FoldFn;

/// Messages kept per session.
pub(crate) const RING: usize = 500;
/// How far before the end a first read starts: enough for a page of
/// messages in all but records of a few huge tool results.
const FIRST_BACK: u64 = 512 * 1024;
/// The most one catch-up reads; the rest is read on the next change.
const READ_CAP: u64 = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Held {
    pub m: ConvoMsg,
    /// The change number this message last changed at.
    pub rev: u64,
}

pub(crate) struct Convo {
    pub session: String,
    pub path: PathBuf,
    pub fold_fn: FoldFn,
    /// Differs for every new reading of a record: a cursor of another
    /// epoch is answered with a snapshot.
    pub epoch: u64,
    pub rev: u64,
    /// The newest change number of a message the ring let go; a cursor
    /// older than it may have missed that message.
    pub dropped_rev: u64,
    pub ring: VecDeque<Held>,
    fold: ConvoFold,
    /// Where reading the record started.
    from: u64,
    /// The record's inode, to tell a new file of the same name.
    ino: u64,
}

struct Sink<'a> {
    ring: &'a mut VecDeque<Held>,
    rev: &'a mut u64,
    dropped_rev: &'a mut u64,
    changed: bool,
}

impl ConvoSink for Sink<'_> {
    fn message(&mut self, m: ConvoMsg) {
        *self.rev += 1;
        if self.ring.len() == RING
            && let Some(old) = self.ring.pop_front()
        {
            *self.dropped_rev = (*self.dropped_rev).max(old.rev);
        }
        self.ring.push_back(Held { m, rev: *self.rev });
        self.changed = true;
    }

    fn status(&mut self, seq: u64, s: CallStatus) {
        if let Some(h) = self.ring.iter_mut().rev().find(|h| h.m.seq == seq)
            && h.m.status != Some(s)
        {
            *self.rev += 1;
            h.m.status = Some(s);
            h.rev = *self.rev;
            self.changed = true;
        }
    }
}

fn new_epoch() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    // distinct within this process and across its restarts
    (t & !0xffff) | (N.fetch_add(1, Ordering::Relaxed) & 0xffff)
}

impl Convo {
    pub fn new(session: String, path: PathBuf, fold_fn: FoldFn) -> Convo {
        Convo { session, path, fold_fn, epoch: new_epoch(), rev: 0, dropped_rev: 0, ring: VecDeque::new(), fold: ConvoFold::from_start(), from: 0, ino: 0 }
    }

    /// Fold what was appended to the record since the last read; true
    /// when a message came or changed.  A record replaced or cut short
    /// is read again from near its end under a new epoch.
    pub fn catch_up(&mut self) -> bool {
        let Ok(mut f) = File::open(&self.path) else { return false };
        let Ok(meta) = f.metadata() else { return false };
        let len = meta.len();
        if self.ino == 0 || meta.ino() != self.ino || len < self.fold.at {
            self.restart(meta.ino(), len);
        }
        if len == self.fold.at {
            return false;
        }
        let want = (len - self.fold.at).min(READ_CAP);
        let mut buf = Vec::with_capacity(want as usize);
        if f.seek(SeekFrom::Start(self.fold.at)).is_err() || (&mut f).take(want).read_to_end(&mut buf).is_err() {
            return false;
        }
        let mut sink = Sink { ring: &mut self.ring, rev: &mut self.rev, dropped_rev: &mut self.dropped_rev, changed: false };
        (self.fold_fn)(&buf, &mut self.fold, &ConvoCaps::DEFAULT, &mut sink);
        sink.changed
    }

    fn restart(&mut self, ino: u64, len: u64) {
        let had = self.ino != 0;
        self.ino = ino;
        self.from = len.saturating_sub(FIRST_BACK);
        self.fold = ConvoFold::from(self.from);
        if had {
            self.epoch = new_epoch();
            self.rev = 0;
            self.dropped_rev = 0;
            self.ring.clear();
        }
    }

    /// Whether the ring still holds every change after `rev` of `epoch`.
    pub fn has_since(&self, epoch: u64, rev: u64) -> bool {
        epoch == self.epoch && rev >= self.dropped_rev && rev <= self.rev
    }

    /// The messages that changed after `rev`, oldest first.
    pub fn since(&self, rev: u64) -> Vec<ConvoMsg> {
        self.ring.iter().filter(|h| h.rev > rev).map(|h| h.m.clone()).collect()
    }

    /// The newest `n` messages, and whether older ones exist (in the
    /// ring, let go from it, or before where reading started).
    pub fn newest(&self, n: usize) -> (Vec<ConvoMsg>, bool) {
        let skip = self.ring.len().saturating_sub(n);
        let older = skip > 0 || self.dropped_rev > 0 || self.from > 0;
        (self.ring.iter().skip(skip).map(|h| h.m.clone()).collect(), older)
    }
}
