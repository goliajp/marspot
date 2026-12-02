//! A device's subscriptions: the pane list, and up to four
//! conversations.  Each is a thread of its own on a control socket
//! connection of its own, asleep until the shell writes a change.
//!
//! The shell's socket goes away while the shell replaces its image and
//! comes back after.  A subscription whose connection ended without
//! being stopped tries again every `RETRY` for up to `RESUME_WITHIN`,
//! from what it last sent: the pane list as the difference from the
//! rows the device holds, a conversation from its cursor (the shell
//! answers with a fresh snapshot when the cursor is not its own).  The
//! shell ends a conversation's subscription with a `gone` line when its
//! pane no longer holds it; that one is not tried again.  A
//! subscription that ends for good leaves the table, so the device can
//! ask for it again.

use std::collections::HashMap;
use std::io;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use marspot_json::Value;
use marspot_remote_proto::{Cursor, Msg, refusal};

use crate::ctl::{Ctl, big, obj};
use crate::link::CONTROL;
use crate::rows::{self, Panes};
use crate::serve::{Device, Shared, pane_of, refuse, refused, send};

const RETRY: Duration = Duration::from_millis(250);
const RESUME_WITHIN: Duration = Duration::from_secs(60);

/// What a subscription follows, with where the device is in it.
pub(crate) enum What {
    Panes(Option<Cursor>),
    /// A session id and the cursor of its conversation.
    Convo(String, Option<Cursor>),
}

struct Entry {
    serial: u64,
    stop: Arc<AtomicBool>,
    conn: Arc<Mutex<Option<UnixStream>>>,
}

impl Entry {
    fn end(&self) {
        self.stop.store(true, Ordering::Release);
        if let Some(c) = lock(&self.conn).as_ref() {
            let _ = c.shutdown(std::net::Shutdown::Both);
        }
    }
}

type Table = Arc<Mutex<HashMap<String, Entry>>>;

pub(crate) struct Subs {
    dev: Device,
    out: Shared,
    table: Table,
    serial: AtomicU64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Subs {
    pub fn new(dev: &Device, out: &Shared) -> Subs {
        Subs { dev: dev.clone(), out: Arc::clone(out), table: Arc::new(Mutex::new(HashMap::new())), serial: AtomicU64::new(0) }
    }

    /// Conversations followed, not counting `session`.
    pub fn convos_but(&self, session: &str) -> usize {
        lock(&self.table).keys().filter(|k| !k.is_empty() && *k != session).count()
    }

    /// Follow `what` under `key` ("" for the panes), in place of what
    /// was followed under it.
    pub fn start(&self, key: String, what: What) {
        let serial = self.serial.fetch_add(1, Ordering::Relaxed);
        let e = Entry { serial, stop: Arc::new(AtomicBool::new(false)), conn: Arc::new(Mutex::new(None)) };
        let run = Run { dev: self.dev.clone(), out: Arc::clone(&self.out), stop: Arc::clone(&e.stop), conn: Arc::clone(&e.conn) };
        let (table, k) = (Arc::clone(&self.table), key.clone());
        let mut t = lock(&self.table);
        if let Some(old) = t.remove(&key) {
            old.end();
        }
        let spawned = std::thread::Builder::new().name("remote-sub".into()).spawn(move || {
            run.follow(what);
            let mut t = lock(&table);
            if t.get(&k).is_some_and(|e| e.serial == serial) {
                t.remove(&k);
            }
        });
        match spawned {
            Ok(_) => {
                t.insert(key, e);
            }
            Err(_) => {
                drop(t);
                refuse(&self.out, 0, refusal::TOO_MANY, "no thread for the subscription");
            }
        }
    }

    pub fn stop(&self, key: &str) {
        if let Some(e) = lock(&self.table).remove(key) {
            e.end();
        }
    }

    pub fn stop_all(&self) {
        for (_, e) in lock(&self.table).drain() {
            e.end();
        }
    }
}

/// How one connection's run of a subscription ended.
enum End {
    /// Nothing more to follow, or the device is gone.
    Done,
    /// The shell's side ended after the subscription was answered, at
    /// the time given.
    Lost(Instant),
    /// The shell could not be reached or did not answer.
    Unreached(io::Error),
}

struct Run {
    dev: Device,
    out: Shared,
    stop: Arc<AtomicBool>,
    conn: Arc<Mutex<Option<UnixStream>>>,
}

impl Run {
    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Acquire)
    }

    fn follow(&self, what: What) {
        let (mut cursor, session) = match what {
            What::Panes(c) => (c, None),
            What::Convo(s, c) => (c, Some(s)),
        };
        let mut table = None;
        // the first loss of a run of them: connections that each end
        // soon after their answer do not move it, so they stop with the
        // rest at RESUME_WITHIN; one that lived that long ends the run
        let mut lost_at: Option<Instant> = None;
        while !self.stopped() {
            let resuming = lost_at.is_some();
            let opened = Instant::now();
            let end = match self.connect() {
                Err(e) => End::Unreached(e),
                Ok(None) => End::Done,
                Ok(Some(ctl)) => match &session {
                    None => self.panes(ctl, &mut table, cursor),
                    Some(s) => self.convo(ctl, s, &mut cursor, resuming),
                },
            };
            if opened.elapsed() >= RESUME_WITHIN {
                lost_at = None;
            }
            let why = match end {
                End::Done => return,
                End::Lost(at) => {
                    lost_at.get_or_insert(at);
                    "the shell keeps ending the subscription".to_string()
                }
                End::Unreached(e) => format!("the shell is not reachable: {e}"),
            };
            if lost_at.is_none_or(|t| t.elapsed() >= RESUME_WITHIN) {
                if !self.stopped() {
                    refuse(&self.out, 0, refusal::BAD_REQUEST, &why);
                }
                return;
            }
            std::thread::sleep(RETRY);
        }
    }

    /// A control connection this subscription's `end` can shut; None
    /// when it was stopped meanwhile.
    fn connect(&self) -> io::Result<Option<Ctl>> {
        let ctl = Ctl::open(&self.dev.control, self.dev.answer_within)?;
        *lock(&self.conn) = Some(ctl.closer()?);
        Ok((!self.stopped()).then_some(ctl))
    }

    /// Follow the pane list.  `table` is what the device holds: empty
    /// at the first connection, kept across the next ones.
    fn panes(&self, mut ctl: Ctl, table: &mut Option<Panes>, cursor: Option<Cursor>) -> End {
        let first = match ctl.request("events.subscribe", obj(vec![])) {
            Ok(Ok(v)) => v,
            Ok(Err(r)) => return End::Unreached(refused(r)),
            Err(e) => return End::Unreached(e),
        };
        ctl.follow();
        let list = first.get("panes").unwrap_or(&Value::Null);
        let fresh = table.is_none();
        let t = table.get_or_insert_with(|| Panes::new(self.dev.epoch));
        let m = if fresh {
            t.update(list);
            match cursor.and_then(|c| t.since(c)) {
                Some((rows, gone)) => Some(Msg::PanesDelta { cursor: t.cursor(), rows, gone }),
                None => Some(Msg::PanesSnapshot { cursor: t.cursor(), rows: t.rows().to_vec() }),
            }
        } else {
            delta(t, list)
        };
        if m.is_some_and(|m| send(&self.out, CONTROL, &m).is_err()) {
            return End::Done;
        }
        while let Ok(Some(ev)) = ctl.line() {
            if let Some(m) = delta(t, ev.get("panes").unwrap_or(&Value::Null))
                && send(&self.out, CONTROL, &m).is_err()
            {
                return End::Done;
            }
        }
        End::Lost(Instant::now())
    }

    fn convo(&self, mut ctl: Ctl, session: &str, cursor: &mut Option<Cursor>, resuming: bool) -> End {
        let pane = match pane_of(&self.dev, session) {
            Ok(Some(p)) => p,
            // after the shell came back its panes may not be listed yet
            Ok(None) if resuming => return End::Unreached(io::Error::other("no pane holds that session")),
            Ok(None) => {
                refuse(&self.out, 0, refusal::UNKNOWN_SESSION, "no pane holds that session");
                return End::Done;
            }
            Err(e) => return End::Unreached(e),
        };
        let mut args = vec![("target", Value::from(pane.to_string()))];
        if let Some(c) = cursor {
            args.push(("epoch", c.epoch.to_string().into()));
            args.push(("rev", c.rev.to_string().into()));
        }
        let mut v = match ctl.request("convo.subscribe", obj(args)) {
            Ok(Ok(v)) => v,
            Ok(Err(r)) => return End::Unreached(refused(r)),
            Err(e) => return End::Unreached(e),
        };
        ctl.follow();
        loop {
            // the shell's last line when the pane closed or its agent left
            if v.get("gone").and_then(Value::bool) == Some(true) {
                refuse(&self.out, 0, refusal::UNKNOWN_SESSION, "no pane holds that session any more");
                return End::Done;
            }
            if v.str_at("session") != Some(session) {
                refuse(&self.out, 0, refusal::UNKNOWN_SESSION, "the pane moved to another session");
                return End::Done;
            }
            let at = Cursor { epoch: big(&v, "epoch"), rev: big(&v, "rev") };
            let msgs = rows::convo_msgs(&v);
            let m = if v.get("snapshot").and_then(Value::bool) == Some(true) {
                Msg::ConvoSnapshot { session: session.into(), cursor: at, msgs, older: v.get("older").and_then(Value::bool) == Some(true) }
            } else {
                Msg::ConvoDelta { session: session.into(), cursor: Some(at), msgs }
            };
            if send(&self.out, CONTROL, &m).is_err() {
                return End::Done;
            }
            *cursor = Some(at);
            match ctl.line() {
                Ok(Some(next)) => v = next,
                _ => return End::Lost(Instant::now()),
            }
        }
    }
}

/// What changed in the shell's list since the rows `t` holds.
fn delta(t: &mut Panes, list: &Value) -> Option<Msg> {
    let (rows, gone) = t.update(list);
    (!rows.is_empty() || !gone.is_empty()).then(|| Msg::PanesDelta { cursor: t.cursor(), rows, gone })
}
