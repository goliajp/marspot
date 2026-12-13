//! What a timed move ends in the home it leaves, and the test stand-in
//! for the worker on the asking side.
//!
//! A timed move goes whatever the session is doing.  Its sub-agents are
//! threads of their own in the old home's daemon: ending the TUI and
//! letting go of the parent leaves them at work there, spending on the
//! account the move leaves (the account the credits rule moves off is
//! the one paying).  So the running turn of the thread and of every
//! thread it started, at any depth, is interrupted.

use std::path::Path;

use marspot_peer::json::{Value, obj};
use marspot_peer::rpc::RpcError;
use marspot_term::{lx_info, lx_warn};

use super::super::moving_checks::working_descendants;
use crate::plugins::handoff::running_turn;
use super::super::worker::Worker;
#[cfg(test)]
use super::{Ask, Event, LATER, connect, verdicts};

impl Worker {
    /// Interrupts `thread`'s running turn, `turn`, and the running turn
    /// of each of its sub-agents at work.
    pub(in crate::plugins::peerbus) fn interrupt(&mut self, sid: u64, home: &Path, thread: &str, turn: Option<&str>) -> bool {
        let children: Vec<String> = match self.loaded_states(home) {
            Ok(l) => working_descendants(&l, thread).into_iter().map(str::to_string).collect(),
            Err(e) => {
                lx_warn!("peerbus.move.children_unknown", &e.to_string(), sid = sid);
                Vec::new()
            }
        };
        lx_info!("peerbus.move.timed", &format!("turn={} sub_agents={}", u8::from(turn.is_some()), children.len()), sid = sid);
        // The worker can bind before the first turn and miss its start notification.
        let observed = if turn.is_none() {
            self.running_turn_in(home, thread)
        } else {
            None
        };
        let mut interrupted = turn.or(observed.as_deref()).is_some_and(|turn| self.interrupt_turn(sid, home, thread, turn));
        for child in &children {
            if let Some(turn) = self.running_turn_in(home, child) {
                interrupted |= self.interrupt_turn(sid, home, child, &turn);
            }
        }
        interrupted
    }

    fn running_turn_in(&mut self, home: &Path, thread: &str) -> Option<String> {
        match self.read_running_turn(home, thread) {
            Ok(turn) => turn,
            Err(e) => {
                lx_warn!("peerbus.move.interrupt_failed", &e.to_string(), thread = thread.to_string());
                None
            }
        }
    }

    pub(in crate::plugins::peerbus) fn read_running_turn(&mut self, home: &Path, thread: &str) -> Result<Option<String>, RpcError> {
        self.latest_turn_page(home, thread).map(|r| running_turn(&r))
    }

    pub(in crate::plugins::peerbus) fn latest_failed_for_usage(&mut self, home: &Path, thread: &str) -> bool {
        let Ok(page) = self.latest_turn_page(home, thread) else { return false };
        page.get("data").and_then(|data| data.arr().first()).is_some_and(|turn| {
            turn.str_at("status") == Some("failed") && super::super::refusal::usage_refused(turn)
        })
    }

    pub(super) fn latest_turn_page(&mut self, home: &Path, thread: &str) -> Result<Value, RpcError> {
        let params = obj([("threadId", Value::from(thread)), ("limit", Value::from(1i64)), ("itemsView", Value::from("notLoaded"))]);
        self.call(home, "thread/turns/list", params)
    }

    pub(in crate::plugins::peerbus) fn interrupt_turn(&mut self, sid: u64, home: &Path, thread: &str, turn: &str) -> bool {
        let p = obj([("threadId", Value::from(thread)), ("turnId", Value::from(turn))]);
        if let Err(e) = self.call(home, "turn/interrupt", p) {
            lx_warn!("peerbus.move.interrupt_failed", &e.to_string(), sid = sid, thread = thread.to_string());
            return false;
        }
        true
    }
}

/// A stand-in for the worker, for tests on the asking side: takes
/// asks and answers none.
#[cfg(test)]
pub(crate) struct Listener(marspot_chan::Receiver<Event>);

#[cfg(test)]
impl Listener {
    pub(crate) fn connect() -> Listener {
        let (tx, rx) = marspot_chan::sync_channel(8);
        connect(Some(tx));
        verdicts();
        LATER.lock().unwrap().clear();
        Listener(rx)
    }

    /// The next ask, if one came.
    pub(crate) fn next(&self) -> Option<Ask> {
        while let Ok(e) = self.0.try_recv() {
            if let Event::Move(a) = e {
                return Some(a);
            }
        }
        let mut q = LATER.lock().unwrap();
        (!q.is_empty()).then(|| q.remove(0))
    }
}
