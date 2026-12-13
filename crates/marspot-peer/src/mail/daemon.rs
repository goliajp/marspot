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
use marspot_chan::{Receiver, RecvTimeoutError, SyncSender};
use std::time::Duration;

use crate::json::Value;

use super::book::Book;
use super::control::{self, Request};
use super::courier::{Courier, Job, Letter};
use super::event::Ms;
use super::letter;
use super::machine::MARSPOT;
use super::step::{Effect, Input, Out, Submit};
use super::turns::Turns;

/// What the shell did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parent {
    Exec,
    Exit,
}

pub enum Cmd {
    Req(Request, SyncSender<String>),
    /// A message that arrived at a pane address: its id, or why not.
    Submit(Submit, SyncSender<Result<String, String>>),
    /// Something seen beside the control socket, answered to nobody.
    Input(Input),
    Parent(Parent),
    /// Something beside the record may be due sooner: look again.
    Wake,
}

/// What beside the record comes due at a time of its own: the clock
/// sleeps until the earliest, and calls `tick` once it has passed.
/// `tick` must not wait on a socket: the record's writer runs it, and
/// takes what it returns.
pub trait Clock: Send + Sync {
    fn next_due(&self) -> Option<Ms>;
    fn tick(&self, now: Ms) -> Vec<Input>;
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
    /// Carries out the hand-overs; None in tests of the record alone.
    pub courier: Option<std::sync::Arc<Courier>>,
    /// The turns hooks report, when there is a directory to keep them.
    pub turns: Option<Turns>,
    /// Where hooks and the shell leave what they could not tell.
    pub outbox: Option<std::path::PathBuf>,
}

pub fn now_ms() -> Ms {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as Ms)
}

impl Daemon {
    pub fn new(book: Book, parent: i32, hello_wait: Ms) -> Daemon {
        Daemon { book, parent, hello_wait, effects: 0, exe: super::run::exe_id(&std::env::current_exe().unwrap_or_default()).unwrap_or_default(), hello_until: None, hello_at: None, clock: None, courier: None, turns: None, outbox: None }
    }

    fn take(&mut self, input: Input) -> io::Result<Out> {
        let mut new_id = crate::rand::uuid_v4;
        let out = self.book.take(input, now_ms(), &mut new_id)?;
        self.effects += out.effects.len() as u64;
        self.dispatch(&out.effects);
        Ok(out)
    }

    /// Hand the step's effects to the courier.
    fn dispatch(&self, effects: &[Effect]) {
        let Some(c) = &self.courier else { return };
        for e in effects {
            let job = match e {
                Effect::Deliver { id, pane, note } => {
                    let Some(m) = self.book.mail.open.get(id) else { continue };
                    let body = match self.book.log.read_body(m.accepted_at, id) {
                        Ok(b) => b,
                        Err(e) => {
                            eprintln!("marspot-mail: the text of {id} cannot be read: {e}");
                            continue;
                        }
                    };
                    let letter = if m.from == MARSPOT {
                        Letter::Notice(body)
                    } else {
                        Letter::Frame(letter::stamped(&body, id, note.as_deref(), m.expect_reply).unwrap_or(body))
                    };
                    Job::Deliver { id: id.clone(), to: pane.clone(), letter, held: m.held_until.is_some() }
                }
                Effect::Lookup { id, pane, session } => {
                    // a session that just changed has a transcript nobody reported yet
                    let transcript = self.turns.as_ref().filter(|_| session.is_none()).and_then(|t| t.transcript(pane));
                    Job::Lookup { id: id.clone(), pane: pane.clone(), transcript, fresh: session.is_some() }
                }
                Effect::Show { pane, text } => Job::Show { pane: pane.clone(), text: text.clone() },
                Effect::Notify { sub, to, line } => Job::Notify { sub: sub.clone(), to: to.clone(), line: line.clone() },
            };
            c.push(job);
        }
    }

    pub fn serve(&mut self, rx: &Receiver<Cmd>) -> io::Result<End> {
        self.read_outbox()?;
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
                Ok(Cmd::Submit(s, reply)) => {
                    let out = self.take(Input::Submit(s))?;
                    let _ = reply.send(out.answer.unwrap_or_else(|| Err("not taken".into())));
                }
                Ok(Cmd::Input(input)) => drop(self.take(input)?),
                Ok(Cmd::Parent(Parent::Exit)) | Err(RecvTimeoutError::Disconnected) => return Ok(End::ParentExited),
                Ok(Cmd::Parent(Parent::Exec)) => self.exec_seen(),
                Ok(Cmd::Wake) | Err(RecvTimeoutError::Timeout) => {}
            }
            let now = now_ms();
            if let Some(c) = self.clock.clone().filter(|c| c.next_due().is_some_and(|t| t <= now)) {
                for input in c.tick(now) {
                    self.take(input)?;
                }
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

    fn hello(&mut self, pid: i32) -> io::Result<String> {
        // the shell is back: what it could not report meanwhile is in the outbox
        self.read_outbox()?;
        Ok(self.hello_answer(pid))
    }

    fn hello_answer(&mut self, pid: i32) -> String {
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

    pub(super) fn request(&mut self, req: Request) -> io::Result<String> {
        Ok(match req {
            Request::Hello { pid } => self.hello(pid)?,
            Request::Outbox => {
                self.read_outbox()?;
                control::ok(vec![])
            }
            Request::Turn(r, sending) => {
                if sending.is_some() {
                    self.book.mail.panes.entry(r.pane.clone()).or_default().sending = sending;
                }
                self.turn(r)?
            }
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
            Request::Asked { from, sending } => {
                let a = self.book.mail.asked(&from);
                let mut fields = vec![("open", a.get("open").cloned().unwrap_or(Value::Null)), ("ended", a.get("ended").cloned().unwrap_or(Value::Null))];
                // only for the send asked about: an older announcement
                // would let an older message pass for it
                let at = self.book.mail.panes.get(&from).and_then(|p| p.sending.as_ref()).filter(|(id, _)| sending.as_ref() == Some(id)).map(|(_, at)| *at);
                if let Some(at) = at {
                    fields.push(("sending_at", at.into()));
                }
                control::ok(fields)
            }
            Request::Step(input) => self.step_request(input)?,
        })
    }

    /// A hook's report of its session's turn.
    fn turn(&mut self, r: super::turns::Report) -> io::Result<String> {
        let Some(inputs) = self.turns.as_mut().map(|t| t.report(r, now_ms())) else { return Ok(control::err("no turns are kept here")) };
        let mut ids = Vec::new();
        for input in inputs {
            let started = match &input {
                Input::TurnStarted { ids, .. } | Input::ThreadRead { ids, .. } => ids.clone(),
                _ => Vec::new(),
            };
            self.take(input)?;
            ids.extend(started);
        }
        Ok(control::ok(vec![("ids", Value::Arr(ids.into_iter().map(Value::from).collect()))]))
    }

    fn step_request(&mut self, input: Input) -> io::Result<String> {
        // a hand-over of a message the record never had: whoever
        // reported it carries what the record would have
        let unknown = matches!(&input, Input::HandOk { id, .. } if !self.book.mail.open.contains_key(id));
        let out = self.take(input)?;
        Ok(match out.answer {
            Some(Ok(id)) => {
                let status = self.book.mail.status(&id).unwrap_or_default();
                control::ok(vec![("id", id.into()), ("status", status.into())])
            }
            Some(Err(e)) => control::err(&e),
            None if unknown => control::ok(vec![("known", false.into())]),
            None => control::ok(vec![]),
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
                    ("attempt_at", m.attempt_at.map_or(Value::Null, Value::from)),
                    ("owes", (m.owes_reply() && m.answer.is_none()).into()),
                    ("session", m.session.as_deref().map_or(Value::Null, Value::from)),
                    ("turn", m.turn.as_deref().map_or(Value::Null, Value::from)),
                    ("status", mail.status(&m.id).unwrap_or_default().into()),
                ])
            })
            .collect()
    }
}
