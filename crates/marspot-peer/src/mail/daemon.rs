//! The one thread that writes the record.  Requests from the control
//! socket and word of the shell arrive on one bounded channel; between
//! them it sleeps until the earliest time something is due, or for as
//! long as nothing is.
//!
//! Every request is answered after its events are written.  A write
//! that fails stops the process: the record is the truth, and the next
//! start replays it.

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
}

/// Why serving ended.
#[derive(Debug, PartialEq, Eq)]
pub enum End {
    Stopped,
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
    hello_until: Option<Ms>,
    /// A hello came before its exec was seen.
    hello_early: bool,
}

pub fn now_ms() -> Ms {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as Ms)
}

impl Daemon {
    pub fn new(book: Book, parent: i32, hello_wait: Ms) -> Daemon {
        Daemon { book, parent, hello_wait, effects: 0, hello_until: None, hello_early: false }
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
            let due = [self.book.mail.next_due(), self.hello_until].into_iter().flatten().min();
            let cmd = match due {
                Some(t) => rx.recv_timeout(Duration::from_millis((t - now_ms()).max(0) as u64)),
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match cmd {
                Ok(Cmd::Req(req, reply)) => {
                    let stop = req == Request::Stop;
                    let answer = self.request(req)?;
                    let _ = reply.send(answer);
                    if stop {
                        return Ok(End::Stopped);
                    }
                }
                Ok(Cmd::Parent(Parent::Exit)) | Err(RecvTimeoutError::Disconnected) => return Ok(End::ParentExited),
                Ok(Cmd::Parent(Parent::Exec)) => self.exec_seen(),
                Err(RecvTimeoutError::Timeout) => {}
            }
            let now = now_ms();
            if self.hello_until.is_some_and(|t| t <= now) {
                return Ok(End::NoHello);
            }
            if self.book.mail.next_due().is_some_and(|t| t <= now) {
                self.take(Input::Tick)?;
            }
        }
    }

    /// The exec event and the new image's hello race: whichever comes
    /// second settles it.
    fn exec_seen(&mut self) {
        if self.hello_early {
            self.hello_early = false;
        } else {
            self.hello_until = Some(now_ms() + self.hello_wait);
        }
    }

    fn hello(&mut self, pid: i32) -> String {
        if pid != self.parent {
            return control::err(&format!("this message process serves pid {}", self.parent));
        }
        if self.hello_until.take().is_none() {
            self.hello_early = true;
        }
        control::ok(vec![("pid", i64::from(std::process::id()).into())])
    }

    fn request(&mut self, req: Request) -> io::Result<String> {
        Ok(match req {
            Request::Hello { pid } => self.hello(pid),
            Request::Stop => control::ok(vec![]),
            Request::Status => control::ok(vec![
                ("pid", i64::from(std::process::id()).into()),
                ("parent", i64::from(self.parent).into()),
                ("open", (self.book.mail.open.len() as i64).into()),
                ("awaiting_hello", self.hello_until.is_some().into()),
                ("effects", (self.effects as i64).into()),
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
