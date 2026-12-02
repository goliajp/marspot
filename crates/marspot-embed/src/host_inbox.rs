//! The host's inbox on disk: every message to the host, and every one
//! a session whose inbound goes through the host was sent from outside,
//! kept under a number that never changes until the host acknowledges
//! it.  An event only says that one arrived; the host reads them with
//! `inbox_read` and lets go of them with `inbox_ack`, so a host that
//! missed events, or was killed, loses none that an event announced.
//!
//! One file of records (`inbox/messages`, one JSON line each, appended
//! and synced with `fsync(2)` before the event goes out: past a crash
//! of the host or the kernel, not a power cut) and one of the number last
//! acknowledged (`inbox/acked`).  An acknowledgement writes the
//! records still unread to a new file in place of the old.  A record
//! a crash cut short is removed when the inbox is opened again: no
//! event had told the host of it.  Readable by this user only.  What waits
//! unread is held to a count and a size; past either a new message is
//! refused and its sender told, never dropped unseen.

use std::fs::OpenOptions;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use marspot_json::{Value, obj};
use marspot_term::to_drive;
use marspot_peer::frame::{self, DropReason, Receipt};

use crate::error::Error;
use crate::inner::Inner;
use crate::root::Root;
use crate::types::{Class, Event, SessionId};
use crate::Embed;

/// A message's number in the host's inbox; numbers only grow.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct InboxId(pub u64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboxMessage {
    pub id: InboxId,
    /// the session or helper it was sent to; `None`: the host itself
    pub to: Option<SessionId>,
    pub from: String,
    /// what the sender says of itself
    pub from_class: Class,
    pub text: String,
    /// the sender's address
    pub reply_to: Option<String>,
    pub received_at: SystemTime,
}

/// A message before it has a number.
pub(crate) struct Incoming {
    pub to: Option<SessionId>,
    pub from: String,
    pub from_class: Class,
    pub text: String,
    pub reply_to: Option<String>,
}

pub(crate) struct Store {
    dir: PathBuf,
    next: u64,
    acked: u64,
    /// unread: how many, how many bytes of records
    count: u32,
    bytes: u64,
    cap_count: u32,
    cap_bytes: u64,
}

/// Why a message was not taken.
#[derive(Debug)]
pub(crate) enum Refused {
    Full { count: u32, bytes: u64 },
    Io(io::Error),
}

fn record(m: &InboxMessage) -> String {
    let at = m.received_at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let mut v = obj([
        ("id", Value::from(m.id.0 as i64)),
        ("from", Value::from(m.from.as_str())),
        ("bypass", Value::from(m.from_class == Class::Bypass)),
        ("text", Value::from(m.text.as_str())),
        ("at", Value::from(at)),
    ]);
    if let Some(s) = m.to {
        v.set("to", Value::from(s.0 as i64));
    }
    if let Some(r) = &m.reply_to {
        v.set("replyTo", Value::from(r.as_str()));
    }
    let mut line = v.to_json();
    line.push('\n');
    line
}

fn parse(line: &str) -> Option<InboxMessage> {
    let v = marspot_json::parse(line).ok()?;
    let num = |k: &str| v.get(k).and_then(Value::i64).and_then(|n| u64::try_from(n).ok());
    Some(InboxMessage {
        id: InboxId(num("id")?),
        to: num("to").map(SessionId),
        from: v.str_at("from")?.to_string(),
        from_class: if v.get("bypass").and_then(Value::bool) == Some(true) { Class::Bypass } else { Class::Prompting },
        text: v.str_at("text")?.to_string(),
        reply_to: v.str_at("replyTo").map(str::to_string),
        received_at: UNIX_EPOCH + Duration::from_millis(num("at")?),
    })
}

/// A record cut short by a crash in the middle of an append, removed:
/// the next append would run on from it and both lines would fail to
/// read.  No event had told the host of the cut record.
fn heal(path: &Path) -> io::Result<()> {
    let text = match std::fs::read(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if text.last().is_none_or(|b| *b == b'\n') {
        return Ok(());
    }
    let keep = text.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    let f = OpenOptions::new().write(true).open(path)?;
    f.set_len(keep as u64)?;
    to_drive::file(&f)
}

/// `dir/name` replaced by `text` whole: written and synced under
/// another name, renamed, and the rename synced.
fn replace(dir: &Path, name: &str, text: &str) -> io::Result<()> {
    let tmp = dir.join(format!("{name}.tmp"));
    let mut f = OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    f.write_all(text.as_bytes())?;
    to_drive::file(&f)?;
    std::fs::rename(&tmp, dir.join(name))?;
    to_drive::dir(dir)
}

impl Store {
    /// The inbox of `root` as the last host left it.
    pub(crate) fn open(root: &Root, cap_count: u32, cap_bytes: u64) -> io::Result<Store> {
        let dir = root.path().join("inbox");
        crate::launch_args::private_dir(&dir)?;
        // names an earlier host made and was killed before syncing
        // are synced by no later append, which finds them there
        to_drive::dir(root.path())?;
        to_drive::dir(&dir)?;
        heal(&dir.join("messages"))?;
        let acked = std::fs::read_to_string(dir.join("acked")).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0);
        let mut s = Store { dir, next: acked + 1, acked, count: 0, bytes: 0, cap_count, cap_bytes };
        for (m, len) in s.unread_with_len() {
            s.next = s.next.max(m.id.0 + 1);
            s.count += 1;
            s.bytes += len;
        }
        Ok(s)
    }

    fn file(&self) -> PathBuf {
        self.dir.join("messages")
    }

    /// The records after the last acknowledged, with their lengths.
    fn unread_with_len(&self) -> Vec<(InboxMessage, u64)> {
        let text = std::fs::read_to_string(self.file()).unwrap_or_default();
        text.lines().filter_map(|l| Some((parse(l)?, l.len() as u64 + 1))).filter(|(m, _)| m.id.0 > self.acked).collect()
    }

    /// Keep `m` under the next number, written and synced.
    pub(crate) fn append(&mut self, m: Incoming) -> Result<InboxId, Refused> {
        let msg = InboxMessage {
            id: InboxId(self.next),
            to: m.to,
            from: m.from,
            from_class: m.from_class,
            text: m.text,
            reply_to: m.reply_to,
            received_at: SystemTime::now(),
        };
        let line = record(&msg);
        if self.count >= self.cap_count || self.bytes + line.len() as u64 > self.cap_bytes {
            return Err(Refused::Full { count: self.count, bytes: self.bytes });
        }
        let new = !self.file().exists();
        let mut f = OpenOptions::new().create(true).append(true).mode(0o600).open(self.file()).map_err(Refused::Io)?;
        f.write_all(line.as_bytes()).and_then(|()| to_drive::file(&f)).map_err(Refused::Io)?;
        if new {
            to_drive::dir(&self.dir).map_err(Refused::Io)?;
        }
        self.next += 1;
        self.count += 1;
        self.bytes += line.len() as u64;
        Ok(msg.id)
    }

    /// Up to `max` unread messages after `after` (else after the last
    /// acknowledged), oldest first.
    pub(crate) fn read(&self, after: Option<InboxId>, max: usize) -> Vec<InboxMessage> {
        let after = after.map_or(self.acked, |a| a.0.max(self.acked));
        self.unread_with_len().into_iter().map(|(m, _)| m).filter(|m| m.id.0 > after).take(max).collect()
    }

    /// Let go of every message up to `id`.
    pub(crate) fn ack(&mut self, id: InboxId) -> io::Result<()> {
        let id = id.0.min(self.next - 1);
        if id <= self.acked {
            return Ok(());
        }
        replace(&self.dir, "acked", &format!("{id}\n"))?;
        self.acked = id;
        let left = self.unread_with_len();
        let text: String = left.iter().map(|(m, _)| record(m)).collect();
        replace(&self.dir, "messages", &text)?;
        self.count = left.len() as u32;
        self.bytes = text.len() as u64;
        Ok(())
    }
}

/// A message as it came in: what is kept, and where to tell its sender
/// when it is refused.
pub(crate) struct Arrived {
    pub m: Incoming,
    /// the frame's own `from`, an address
    pub sender: Option<String>,
    pub msg_id: Option<String>,
}

/// Keep `a` and wake the host, or refuse it back to its sender.
pub(crate) fn take_in(inner: &Inner, a: Arrived) {
    let to = a.m.to;
    let kept = inner.inbox().append(a.m);
    let (receipt, why) = match kept {
        Ok(id) => return inner.emit(Event::Inbox { id, to }),
        Err(Refused::Full { count, bytes }) => (
            Receipt::Dropped(DropReason::QueueFull),
            format!("the inbox of host {} is full ({count} messages, {bytes} bytes unread); nothing was delivered", inner.host.as_str()),
        ),
        Err(Refused::Io(e)) => (Receipt::Refused, format!("host {} could not keep the message: {e}", inner.host.as_str())),
    };
    let Some(socket) = a.sender.as_deref().and_then(|s| s.strip_prefix("uds:")) else { return };
    let me = format!("uds:{}", inner.root.path().join("inbox.sock").display());
    let _ = marspot_peer::inbox::write(socket, &frame::receipt_line(receipt, &me, a.msg_id.as_deref(), &why));
}

impl Embed {
    /// Up to `max` messages after `after`, or after the last one
    /// acknowledged, oldest first.  Reads a file.
    pub fn inbox_read(&self, after: Option<InboxId>, max: usize) -> Vec<InboxMessage> {
        self.inner.inbox().read(after, max)
    }

    /// Let go of every message up to `id`; they are not read again.
    pub fn inbox_ack(&self, id: InboxId) -> Result<(), Error> {
        Ok(self.inner.inbox().ack(id)?)
    }
}

#[cfg(test)]
#[path = "host_inbox_tests.rs"]
mod tests;
