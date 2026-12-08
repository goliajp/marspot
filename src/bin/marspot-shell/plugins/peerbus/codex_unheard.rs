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

use super::codex_mail::{READ_AGAIN_MS, READ_TRIES};
use super::worker::{Binding, Worker};

/// The newest turns looked at; an older one ended long ago.
const TURNS_READ: i64 = 16;

impl Worker {
    /// Once per thread each time it is followed, and after a turn heard to
    /// end in which no user message was; looked at after every event.  A
    /// read that failed is made again on the first event after
    /// `READ_AGAIN_MS`, `READ_TRIES` in a row at most.
    pub(super) fn read_unheard_ends(&mut self) {
        let now = marspot_peer::mail::daemon::now_ms();
        let due = |b: &Binding| !b.turns.ends_read || b.turns.ends_again_at.is_some_and(|t| now >= t);
        let due: Vec<u64> = self.bindings.iter().filter(|(_, b)| b.subscribed && due(b)).map(|(s, _)| *s).collect();
        for sid in due {
            let Some(b) = self.bindings.get_mut(&sid) else { continue };
            b.turns.ends_read = true;
            b.turns.ends_again_at = None;
            let (home, thread) = (b.home.clone(), b.thread.clone());
            let p = obj([("threadId", Value::from(thread.as_str())), ("limit", Value::from(TURNS_READ)), ("itemsView", Value::from("summary"))]);
            let page = self.call(&home, "thread/turns/list", p);
            let Some(b) = self.bindings.get_mut(&sid) else { continue };
            match page {
                Ok(page) => {
                    b.turns.ends_fails = 0;
                    let turns = page.get("data").map_or(&[][..], Value::arr);
                    b.turns.listed(turns);
                    crate::plugins::helpers::confirm_submission(sid, &thread, turns.iter().flat_map(super::codex_turns::client_ids));
                }
                Err(e) => unread(sid, b, &e.to_string(), now),
            }
        }
    }
}

/// The turns of `b`'s thread could not be listed: read again later, or
/// left until the thread is followed anew.
fn unread(sid: u64, b: &mut Binding, why: &str, now: i64) {
    let t = &mut b.turns;
    t.ends_fails = t.ends_fails.saturating_add(1);
    lx_warn!("peerbus.turns_unread", why, sid = sid, tries = t.ends_fails);
    if t.ends_fails < READ_TRIES {
        t.ends_again_at = Some(now + READ_AGAIN_MS);
    } else {
        lx_warn!("peerbus.turns_unread_given_up", "the turns that ended unheard are not read again until the thread is followed anew", sid = sid, tries = t.ends_fails);
    }
}

#[cfg(test)]
#[path = "codex_unheard_tests.rs"]
mod tests;
