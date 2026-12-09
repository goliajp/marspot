//! Carrying out what the record decides: handing a message to the
//! session a pane runs, asking whether a session has one, and saying a
//! line for the person.  One thread does it, so the record's writer
//! never waits on a socket; what became of each hand-over goes back to
//! the writer as an observation (`Input`).
//!
//! Handing over to a Claude session is writing its socket, and that is
//! the hand-over.  A Codex, Gemini or Kimi session is reached through
//! the inbox marspot keeps for it, and the shell reports the hand-over
//! when the session took the message (Codex) or it was put where the
//! session's hook takes it (Gemini, Kimi).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};

use crate::panes::{self, Pane};

use super::letter;
use super::step::Input;

/// Jobs waiting at once.  Each open message has at most one hand-over
/// under way, so this is never reached by the record's own decisions.
const MAX_JOBS: usize = 8192;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Letter {
    /// A whole frame, as it goes into the session.
    Frame(String),
    /// marspot's own words, framed once the session's socket is known.
    Notice(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    /// `held`: it was held for a turn of its pane, which a Codex
    /// session is given inside the turn under way (`steered`).
    Deliver { id: String, to: String, letter: Letter, held: bool },
    /// Whether the session in `pane` has message `id`; `transcript`:
    /// the pane's Claude transcript, when one was reported; `fresh`: the
    /// pane's session has just changed, and the new one cannot have it
    /// unless its own transcript shows it.
    Lookup { id: String, pane: String, transcript: Option<PathBuf>, fresh: bool },
    Show { pane: String, text: String },
    /// An idle notice for subscription `sub`, to the subscriber at `to`.
    Notify { sub: String, to: String, line: String },
}

pub type Report = Arc<dyn Fn(Input) + Send + Sync>;

pub struct Courier {
    jobs: Mutex<VecDeque<Job>>,
    wake: Condvar,
}

impl Courier {
    /// The courier and its thread, which reports through `report`.
    pub fn start(report: Report) -> std::io::Result<Arc<Courier>> {
        let c = Arc::new(Courier { jobs: Mutex::new(VecDeque::new()), wake: Condvar::new() });
        let me = c.clone();
        std::thread::Builder::new().name("mail-courier".into()).spawn(move || me.run(&report))?;
        Ok(c)
    }

    pub fn push(&self, job: Job) {
        let mut q = self.jobs.lock().unwrap();
        if q.len() >= MAX_JOBS {
            eprintln!("marspot-mail: the courier is {MAX_JOBS} jobs behind; one is left to its message's limit");
            return;
        }
        q.push_back(job);
        self.wake.notify_one();
    }

    fn run(&self, report: &Report) {
        loop {
            let job = {
                let mut q = self.jobs.lock().unwrap();
                loop {
                    if let Some(j) = q.pop_front() {
                        break j;
                    }
                    q = self.wake.wait(q).unwrap();
                }
            };
            if let Some(input) = carry(job, &super::post::live_panes()) {
                report(input);
            }
        }
    }
}

/// Where a message for `to` goes now: the session socket, and whether
/// the shell reports the hand-over itself.
pub fn target(to: &str, live: &[Pane]) -> Result<(String, bool), String> {
    let path = to.strip_prefix("uds:").ok_or_else(|| format!("{to} is not an address"))?;
    if !panes::is_address(path) {
        return Ok((path.to_string(), false));
    }
    let p = live.iter().find(|p| p.address.as_deref() == Some(path) && p.has_inbox()).ok_or("the pane runs no session now")?;
    let reported = !p.routed && matches!(p.agent.as_deref(), Some("codex" | "gemini" | "kimi"));
    Ok((p.socket.clone(), reported))
}

/// One job; what to tell the record of it.
pub fn carry(job: Job, live: &[Pane]) -> Option<Input> {
    match job {
        Job::Deliver { id, to, letter, held } => {
            if !to.starts_with("uds:") {
                // no way to it: the message waits out its limit
                eprintln!("marspot-mail: {id} is for {to}, which is no address");
                return None;
            }
            let (socket, reported) = match target(&to, live) {
                Ok(t) => t,
                Err(reason) => return Some(Input::HandFailed { id, reason }),
            };
            let line = match letter {
                Letter::Frame(l) => l,
                Letter::Notice(text) => letter::notice(&socket, &id, &text),
            };
            let codex = live.iter().any(|p| p.socket == socket && p.agent.as_deref() == Some("codex"));
            let line = if held && codex { steered(&line) } else { line };
            match crate::inbox::write(&socket, &line) {
                Ok(()) if reported => None,
                Ok(()) => Some(Input::HandOk { id, session: socket }),
                Err(reason) => Some(Input::HandFailed { id, reason }),
            }
        }
        Job::Lookup { id, pane, transcript, fresh } => {
            let p = pane.strip_prefix("uds:").and_then(|a| live.iter().find(|p| p.address.as_deref() == Some(a)));
            if !pane.starts_with("uds:") || p.and_then(|p| p.agent.as_deref()).is_some_and(|a| a != "claude") {
                // the shell and the hooks answer for these
                return None;
            }
            let session = p.map(|p| p.socket.clone());
            let found = transcript.is_some_and(|t| super::turns::took_up(&t, &id)) || (!fresh && busy(p));
            Some(Input::Lookup { id, found, session })
        }
        Job::Notify { sub, to, line } => {
            // a subscriber named by its pane's address is the session there now
            let reason = target(&to, live).and_then(|(socket, _)| crate::inbox::write(&socket, &line)).err();
            Some(Input::Notified { sub, to, reason })
        }
        Job::Show { pane, text } => {
            eprintln!("marspot-mail: for {pane}: {text}");
            None
        }
    }
}

/// A Claude session that is busy keeps what it was handed in memory
/// until its turn ends, where its transcript does not show it yet: it
/// is taken to have it.
fn busy(p: Option<&Pane>) -> bool {
    let Some(p) = p else { return false };
    crate::peers::live_entries().iter().any(|e| e.pid == p.pid && e.status.as_deref() == Some("busy"))
}

/// Frame `line` at priority now.  The shell puts such a message into a
/// Codex thread's turn under way, where a queued one would start a turn
/// of its own after it; with no turn under way it is queued all the
/// same.  Claude Code takes "now" as stopping the turn, so only Codex
/// is given it.
fn steered(line: &str) -> String {
    let Ok(mut v) = crate::json::parse(line.trim_end()) else { return line.to_string() };
    v.set("priority", crate::frame::Priority::Now.as_str().into());
    let mut s = v.to_json();
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::{self, Inbound, Priority};

    #[test]
    fn a_held_message_is_framed_to_go_into_the_turn_under_way() {
        let line = frame::user_line("hi", "uds:/a.sock", Priority::Next, "m-1");
        let Ok(Inbound::User(f)) = frame::parse_line(steered(&line).trim_end()) else { panic!() };
        assert_eq!((f.priority, f.content.as_str(), f.msg_id.as_deref()), (Priority::Now, "hi", Some("m-1")));
        assert!(steered(&line).ends_with('\n'));
    }
}
