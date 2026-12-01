//! The one thread that writes the record.  Requests from the control
//! socket and word of the shell arrive on one bounded channel; between
//! them it sleeps until the earliest time something is due, or for as
//! long as nothing is.
//!
//! Every request is answered after its events are written.  A write
//! that fails stops the process: the record is the truth, and the next
//! start replays it.
//!
//! Times are the wall clock: events carry it, and every limit is an
//! event's time plus a span.  Setting the clock moves the limits with
//! it (forward, they come due at once; back, they come later); the
//! sleep until the next one is computed again after every wakeup.

use std::io;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::time::Duration;

use crate::json::Value;

use super::book::Book;
use super::control::{self, Request};
use super::event::Ms;
use super::step::{Input, Out};

/// What the shell did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parent {
    Exec,
    Exit,
}

pub enum Cmd {
    Req(Request, SyncSender<String>),
    Parent(Parent),
    /// Something beside the record may be due sooner: look again.
    Wake,
}

/// What beside the record comes due at a time of its own: the clock
/// sleeps until the earliest, and calls `tick` once it has passed.
/// `tick` must not wait on a socket: the record's writer runs it.
pub trait Clock: Send + Sync {
    fn next_due(&self) -> Option<Ms>;
    fn tick(&self, now: Ms);
}

/// Why serving ended.
#[derive(Debug, PartialEq, Eq)]
pub enum End {
    Stopped,
    /// Stopped for a message process that takes over the relays.
    HandedOver,
    ParentExited,
    /// The shell exec'd and its new image never said hello: an image
    /// that does not know this process.
    NoHello,
}

pub struct Daemon {
    pub book: Book,
    pub parent: i32,
    /// How long a new image of the shell gets to say hello.
    pub hello_wait: Ms,
    /// Effects the shell has not been asked to carry out (it carries
    /// none yet).
    pub effects: u64,
    /// The binary this process runs (`run::exe_id`), for the shell to
    /// tell an older one.
    pub exe: String,
    hello_until: Option<Ms>,
    /// The last hello not yet matched to an exec: the new image can
    /// say hello before its exec is seen.
    hello_at: Option<Ms>,
    pub clock: Option<std::sync::Arc<dyn Clock>>,
}

pub fn now_ms() -> Ms {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as Ms)
}

impl Daemon {
    pub fn new(book: Book, parent: i32, hello_wait: Ms) -> Daemon {
        Daemon { book, parent, hello_wait, effects: 0, exe: super::run::exe_id(&std::env::current_exe().unwrap_or_default()).unwrap_or_default(), hello_until: None, hello_at: None, clock: None }
    }

    fn take(&mut self, input: Input) -> io::Result<Out> {
        let mut new_id = crate::rand::uuid_v4;
        let out = self.book.take(input, now_ms(), &mut new_id)?;
        self.effects += out.effects.len() as u64;
        Ok(out)
    }

    pub fn serve(&mut self, rx: &Receiver<Cmd>) -> io::Result<End> {
        self.take(Input::Recover)?;
        loop {
            let side = self.clock.as_ref().and_then(|c| c.next_due());
            let due = [self.book.mail.next_due(), self.hello_until, side].into_iter().flatten().min();
            let cmd = match due {
                Some(t) => rx.recv_timeout(Duration::from_millis((t - now_ms()).max(0) as u64)),
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match cmd {
                Ok(Cmd::Req(req, reply)) => {
                    let end = match req {
                        Request::Stop => Some(End::Stopped),
                        Request::Handover => Some(End::HandedOver),
                        _ => None,
                    };
                    let answer = self.request(req)?;
                    let _ = reply.send(answer);
                    if let Some(end) = end {
                        return Ok(end);
                    }
                }
                Ok(Cmd::Parent(Parent::Exit)) | Err(RecvTimeoutError::Disconnected) => return Ok(End::ParentExited),
                Ok(Cmd::Parent(Parent::Exec)) => self.exec_seen(),
                Ok(Cmd::Wake) | Err(RecvTimeoutError::Timeout) => {}
            }
            let now = now_ms();
            if let Some(c) = self.clock.as_ref().filter(|c| c.next_due().is_some_and(|t| t <= now)) {
                c.tick(now);
            }
            if self.hello_until.is_some_and(|t| t <= now) {
                return Ok(End::NoHello);
            }
            if self.book.mail.next_due().is_some_and(|t| t <= now) {
                self.take(Input::Tick)?;
            }
        }
    }

    /// The exec event and the new image's hello race: a hello counts
    /// for the next exec only if it came within the wait before it, and
    /// for that one exec only.
    fn exec_seen(&mut self) {
        let now = now_ms();
        match self.hello_at.take() {
            Some(t) if now - t <= self.hello_wait => {}
            _ => self.hello_until = Some(now + self.hello_wait),
        }
    }

    fn hello(&mut self, pid: i32) -> String {
        if pid != self.parent {
            return control::err(&format!("this message process serves pid {}", self.parent));
        }
        self.hello_at = match self.hello_until.take() {
            Some(_) => None,
            None => Some(now_ms()),
        };
        control::ok(vec![
            ("pid", i64::from(std::process::id()).into()),
            ("proto", super::run::PROTO.into()),
            ("exe", self.exe.as_str().into()),
        ])
    }

    fn request(&mut self, req: Request) -> io::Result<String> {
        Ok(match req {
            Request::Hello { pid } => self.hello(pid),
            Request::Stop | Request::Handover => control::ok(vec![]),
            Request::Side(_) => control::err("not a request for the record"),
            Request::Status => control::ok(vec![
                ("pid", i64::from(std::process::id()).into()),
                ("parent", i64::from(self.parent).into()),
                ("open", (self.book.mail.open.len() as i64).into()),
                ("awaiting_hello", self.hello_until.is_some().into()),
                ("effects", (self.effects as i64).into()),
                ("full", self.book.log.full.into()),
                ("pinned_by", self.book.log.pinned_by(&self.book.mail).filter(|_| self.book.log.full).map_or(Value::Null, |s| Value::from(s.as_str()))),
            ]),
            Request::Open => control::ok(vec![("open", Value::Arr(self.open_list()))]),
            Request::Step(input) => {
                let out = self.take(input)?;
                match out.answer {
                    Some(Ok(id)) => {
                        let status = self.book.mail.status(&id).unwrap_or_default();
                        control::ok(vec![("id", id.into()), ("status", status.into())])
                    }
                    Some(Err(e)) => control::err(&e),
                    None => control::ok(vec![]),
                }
            }
        })
    }

    fn open_list(&self) -> Vec<Value> {
        let mail = &self.book.mail;
        mail.open
            .values()
            .map(|m| {
                crate::json::obj([
                    ("id", m.id.as_str().into()),
                    ("kind", m.kind.name().into()),
                    ("from", m.from.as_str().into()),
                    ("to", m.to.as_str().into()),
                    ("phase", m.phase.name().into()),
                    ("attempt_open", m.attempt_open.into()),
                    ("status", mail.status(&m.id).unwrap_or_default().into()),
                ])
            })
            .collect()
    }
}
