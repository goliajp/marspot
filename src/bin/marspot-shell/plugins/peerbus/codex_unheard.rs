//! Turns of a Codex thread that ended while the shell was not
//! listening, read from the thread once it is followed, and turns heard
//! only from their middle.
//!
//! A thread cannot be subscribed to before its first user message, so
//! the first turn of every new session starts and ends unheard.  So
//! does a turn that ended before the pane was bound, while the shell's
//! image was replaced or while the app-server connection was down.
//! `thread/turns/list` says when each ended and which messages it took
//! up.

use marspot_peer::json::{Value, obj};
use marspot_term::lx_warn;

use super::worker::Worker;

/// The newest turns looked at; an older one ended long ago.
const TURNS_READ: i64 = 16;

impl Worker {
    /// Once per thread each time it is followed, and after a turn heard to
    /// end in which no user message was; looked at after every event.
    pub(super) fn read_unheard_ends(&mut self) {
        let due: Vec<u64> = self.bindings.iter().filter(|(_, b)| b.subscribed && !b.turns.ends_read).map(|(s, _)| *s).collect();
        for sid in due {
            let Some(b) = self.bindings.get_mut(&sid) else { continue };
            b.turns.ends_read = true;
            let (home, thread) = (b.home.clone(), b.thread.clone());
            let p = obj([("threadId", Value::from(thread.as_str())), ("limit", Value::from(TURNS_READ)), ("itemsView", Value::from("summary"))]);
            match self.call(&home, "thread/turns/list", p) {
                Ok(page) => {
                    if let Some(b) = self.bindings.get_mut(&sid) {
                        let turns = page.get("data").map_or(&[][..], Value::arr);
                        b.turns.listed(turns);
                        crate::plugins::helpers::confirm_submission(sid, &thread, turns.iter().flat_map(super::codex_turns::client_ids));
                    }
                }
                Err(e) => lx_warn!("peerbus.turns_unread", &e.to_string(), sid = sid),
            }
        }
    }
}

#[cfg(test)]
#[path = "codex_unheard_tests.rs"]
mod tests;
