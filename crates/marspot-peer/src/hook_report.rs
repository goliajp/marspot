//! What an agent's hook tells marspot's message process about the
//! session it runs in: that a turn is under way and which messages it
//! took up, and that it ended with what text (`mail::turns`).  The hook
//! finds its pane by the session's pid in the pane table; a session in
//! no pane served by a message process reports nothing.
//!
//! The agent waits for its hook, so a report holds it for [`HOLD`] at
//! most.  One the message process has not answered by then is carried
//! on by a child of the hook's, which waits the rest of
//! [`report::WAIT`] on the same connection and then leaves the report
//! in the outbox, as a report always did: never sent twice when the
//! process is only slow, and never lost when it hangs.

use std::io::{ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::envelope::Mode;
use crate::json::{self, Value, obj};
use crate::mail::{report, run};
use crate::panes;

/// The longest a report keeps the agent waiting.
pub const HOLD: Duration = Duration::from_millis(100);

/// [`HOLD`], or `MARSPOT_TEST_HOOK_HOLD_MS` in tests: what the hook says
/// once the message process answered is then tested on any host, not
/// only on one that answers within 100 ms.
pub fn hold() -> Duration {
    std::env::var("MARSPOT_TEST_HOOK_HOLD_MS").ok().and_then(|v| v.parse().ok()).map_or(HOLD, Duration::from_millis)
}

/// When a hook process stops waiting: [`hold`] after it was started,
/// not after it got to run.  The agent waits from the spawn, and on a
/// busy host the exec and the reading of the input can take longer
/// than the hold itself.
pub fn hold_deadline() -> Instant {
    Instant::now() + hold().saturating_sub(crate::proc::own_age().unwrap_or_default())
}

/// One report from a hook.
pub struct Turn<'a> {
    /// The pid the session's registry record is under.
    pub pid: i32,
    pub session: &'a str,
    pub end: bool,
    /// The turn that ended failed.
    pub failed: bool,
    pub ids: Vec<String>,
    /// Those of `ids` that started the turn.
    pub opened: Vec<String>,
    pub transcript: Option<&'a str>,
    pub text: Option<&'a str>,
    pub mode: Option<Mode>,
}

/// Report `t`; the ids the message process took as started, None when
/// nothing was reported or no answer came.
pub fn turn(t: &Turn<'_>) -> Option<Vec<String>> {
    turn_by(t, None, hold_deadline())
}

/// [`turn`], waiting for the answer until `deadline`; `sending`: the
/// tool call about to send a message, announced with the time.
pub fn turn_by(t: &Turn<'_>, sending: Option<&str>, deadline: Instant) -> Option<Vec<String>> {
    let (pane, owner) = panes::served(t.pid)?;
    let addr = pane.address.as_deref()?;
    let mut req = obj([
        ("op", "turn".into()),
        ("pane", format!("uds:{addr}").into()),
        ("session", t.session.into()),
        ("event", if t.end { "end" } else { "seen" }.into()),
        ("ids", Value::Arr(t.ids.iter().map(|i| i.as_str().into()).collect())),
        ("name", pane.target().full_name().into()),
    ]);
    if t.failed {
        // an older message process passes over it
        req.set("failed", true.into());
    }
    if !t.opened.is_empty() {
        req.set("opened", Value::Arr(t.opened.iter().map(|i| i.as_str().into()).collect()));
    }
    if let Some(p) = t.transcript {
        req.set("transcript", p.into());
    }
    if let Some(text) = t.text {
        req.set("text", text.into());
    }
    if let Some(m) = t.mode {
        req.set("mode", m.as_str().into());
    }
    if let Some(s) = sending {
        req.set("sending", s.into());
        req.set("sending_at", crate::mcp::now_ms().into());
    }
    let Handed::Answer(answer) = hand(&panes::mail_dir(&owner), &req.to_json(), deadline) else { return None };
    Some(answer.get("ids").map_or(&[][..], Value::arr).iter().filter_map(|i| i.str().map(str::to_string)).collect())
}

/// What became of a request handed to the message process.
#[derive(Debug)]
pub enum Handed {
    /// Its answer, in time.
    Answer(Value),
    /// Left in the outbox, or carried on by a child that leaves it
    /// there unless the process answers within [`report::WAIT`].
    Later,
    /// It could not even be left in the outbox: why.
    Lost(String),
}

/// `req` to the message process in `dir`: its answer when it came by
/// `deadline`, otherwise the rest left to a child.
pub(crate) fn hand(dir: &Path, req: &str, deadline: Instant) -> Handed {
    hand_then(dir, req, deadline, |_| {})
}

/// [`hand`]; `refused` gets the reason when the answer the child waited
/// for refuses the request, since nobody else hears of it then.
///
/// The child is a fork that goes on without an exec, sound only in a
/// process of one thread: a fork of more can die before it runs (see
/// `marspot_term::launch`) and holds the locks the other threads held.
/// A process with more carries the request on itself instead, holding
/// its agent up to [`report::WAIT`], so it is still neither lost nor
/// sent twice.
pub(crate) fn hand_then(dir: &Path, req: &str, deadline: Instant, refused: impl FnOnce(&str)) -> Handed {
    let start = Instant::now();
    let leave = || report::leave(dir, req).map_or_else(Handed::Lost, |()| Handed::Later);
    let Ok(stream) = marspot_term::uds_path::connect(run::ctl_path(dir)) else {
        // nobody takes connections there: a process reads its outbox
        // when it starts
        return leave();
    };
    let mut call = Call::new(stream, req);
    match call.run(deadline) {
        Step::Answer(v) => return Handed::Answer(v),
        Step::Broken => return leave(),
        Step::Late => {}
    }
    if threads() != Some(1) {
        return carry_on(&mut call, dir, req, start + report::WAIT);
    }
    // SAFETY: this process has one thread, checked just above, so the
    // child holds no lock another thread took; it ends in `_exit`, past
    // nothing of the parent's
    match unsafe { marspot_sys::fork() } {
        0 => {
            detach_stdio();
            if let Handed::Answer(v) = carry_on(&mut call, dir, req, start + report::WAIT)
                && v.get("ok").and_then(Value::bool) == Some(false)
            {
                refused(v.str_at("error").unwrap_or("refused"));
            }
            // SAFETY: ends the child without running the parent's exit work
            unsafe { marspot_sys::_exit(0) }
        }
        pid if pid < 0 => leave(),
        _ => Handed::Later,
    }
}

/// The rest of a late call, until `until`: its answer, or the request
/// left in the outbox.
fn carry_on(call: &mut Call, dir: &Path, req: &str, until: Instant) -> Handed {
    match call.run(until) {
        Step::Answer(v) => Handed::Answer(v),
        Step::Broken | Step::Late => match report::leave(dir, req) {
            Ok(()) => {
                // a process that is up but was slow reads it now
                let _ = report::ask(dir, r#"{"op":"outbox"}"#);
                Handed::Later
            }
            Err(e) => Handed::Lost(e),
        },
    }
}

/// How many threads this process has; None when it cannot be read.
fn threads() -> Option<u32> {
    marspot_proc::proc_stat(std::process::id() as i32).map(|s| s.threads)
}

/// A question to the message process in `dir` whose answer is worth
/// nothing after `deadline`: None past it, and nothing left behind.
pub fn ask_by(dir: &Path, req: &str, deadline: Instant) -> Option<Value> {
    let stream = marspot_term::uds_path::connect(run::ctl_path(dir)).ok()?;
    match Call::new(stream, req).run(deadline) {
        Step::Answer(v) => Some(v),
        Step::Broken | Step::Late => None,
    }
}

/// The agent reads the hook's stdout and waits for it to close: the
/// child must not hold it, nor stdin or stderr.
fn detach_stdio() {
    let Ok(null) = std::fs::OpenOptions::new().read(true).write(true).open("/dev/null") else {
        // the child must not hold the agent's pipes, even without /dev/null
        for fd in 0..3 {
            // SAFETY: plain descriptors this process owns
            unsafe { marspot_sys::close(fd) };
        }
        return;
    };
    for fd in 0..3 {
        // SAFETY: plain descriptors; `null` stays open across the calls
        unsafe { marspot_sys::dup2(null.as_raw_fd(), fd) };
    }
}

/// One request on the control socket, as far as it got.
struct Call {
    stream: UnixStream,
    out: Vec<u8>,
    sent: usize,
    answer: Vec<u8>,
}

enum Step {
    Answer(Value),
    /// The connection failed before an answer.
    Broken,
    /// The deadline came first; the call can go on from here.
    Late,
}

impl Call {
    fn new(stream: UnixStream, req: &str) -> Call {
        Call { stream, out: format!("{}\n", req.trim_end()).into_bytes(), sent: 0, answer: Vec::new() }
    }

    /// Write the rest of the request and read the answer line, until
    /// `deadline`.
    fn run(&mut self, deadline: Instant) -> Step {
        let mut buf = [0u8; 4096];
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Step::Late;
            }
            // a zero timeout would mean none at all
            let left = left.max(Duration::from_millis(1));
            let done = if self.sent < self.out.len() {
                let _ = self.stream.set_write_timeout(Some(left));
                match self.stream.write(&self.out[self.sent..]) {
                    Ok(0) => return Step::Broken,
                    Ok(n) => {
                        self.sent += n;
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            } else {
                let _ = self.stream.set_read_timeout(Some(left));
                match self.stream.read(&mut buf) {
                    Ok(0) => return Step::Broken,
                    Ok(n) => {
                        self.answer.extend_from_slice(&buf[..n]);
                        if let Some(end) = self.answer.iter().position(|b| *b == b'\n') {
                            let line = String::from_utf8_lossy(&self.answer[..end]);
                            return json::parse(&line).map_or(Step::Broken, Step::Answer);
                        }
                        if self.answer.len() > crate::frame::MAX_LINE {
                            return Step::Broken;
                        }
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            };
            match done {
                Ok(()) => {}
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
                Err(_) => return Step::Broken,
            }
        }
    }
}

/// The message process's directory for the session `pid`'s marspot.
pub fn mail_dir_of(pid: i32) -> Option<std::path::PathBuf> {
    panes::served(pid).map(|(_, owner)| panes::mail_dir(&owner))
}

/// Whether `path` names a transcript a hook may hand on: absolute, a
/// `.jsonl` file.
pub fn is_transcript(path: &str) -> bool {
    Path::new(path).is_absolute() && path.ends_with(".jsonl") && !path.contains('\n')
}

#[cfg(test)]
#[path = "hook_report_tests.rs"]
mod tests;
