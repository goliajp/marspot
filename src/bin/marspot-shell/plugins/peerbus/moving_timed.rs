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
use marspot_term::{lx_info, lx_warn};

use super::super::moving_checks::working_descendants;
use crate::plugins::handoff::running_turn;
use super::super::worker::Worker;
#[cfg(test)]
use super::{Ask, Event, LATER, connect, verdicts};

impl Worker {
    /// Interrupts `thread`'s running turn, `turn`, and the running turn
    /// of each of its sub-agents at work.
    pub(in crate::plugins::peerbus) fn interrupt(&mut self, sid: u64, home: &Path, thread: &str, turn: Option<&str>) {
        let children: Vec<String> = match self.loaded_states(home) {
            Ok(l) => working_descendants(&l, thread).into_iter().map(str::to_string).collect(),
            Err(e) => {
                lx_warn!("peerbus.move.children_unknown", &e.to_string(), sid = sid);
                Vec::new()
            }
        };
        lx_info!("peerbus.move.timed", &format!("turn={} sub_agents={}", u8::from(turn.is_some()), children.len()), sid = sid);
        if let Some(turn) = turn {
            self.interrupt_turn(sid, home, thread, turn);
        }
        for child in &children {
            let turns = obj([("threadId", Value::from(child.as_str())), ("limit", Value::from(1i64)), ("itemsView", Value::from("notLoaded"))]);
            match self.call(home, "thread/turns/list", turns) {
                Ok(r) => {
                    if let Some(t) = running_turn(&r) {
                        self.interrupt_turn(sid, home, child, &t);
                    }
                }
                Err(e) => lx_warn!("peerbus.move.interrupt_failed", &e.to_string(), sid = sid, thread = child.clone()),
            }
        }
    }

    fn interrupt_turn(&mut self, sid: u64, home: &Path, thread: &str, turn: &str) {
        let p = obj([("threadId", Value::from(thread)), ("turnId", Value::from(turn))]);
        if let Err(e) = self.call(home, "turn/interrupt", p) {
            lx_warn!("peerbus.move.interrupt_failed", &e.to_string(), sid = sid, thread = thread.to_string());
        }
    }
}

/// A stand-in for the worker, for tests on the asking side: takes
/// asks and answers none.
#[cfg(test)]
pub(crate) struct Listener(std::sync::mpsc::Receiver<Event>);

#[cfg(test)]
impl Listener {
    pub(crate) fn connect() -> Listener {
        let (tx, rx) = std::sync::mpsc::sync_channel(8);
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
