//! The badge menu may interrupt work after checking that the old
//! daemon can give up the thread without leaving queued input behind.

use std::path::Path;

use marspot_term::{lx_info, lx_warn};

use super::Held;
use super::super::moving_checks::{queued, working_descendants};
use super::super::worker::Worker;

impl Worker {
    pub(super) fn interrupt_manual(&mut self, sid: u64, home: &Path, thread: &str, observed: Option<&str>) -> Result<bool, Held> {
        let loaded = self.loaded_states(home).map_err(|e| {
            lx_warn!("peerbus.move.unknown", &e.to_string(), sid = sid);
            Held::Unknown
        })?;
        let Some(parent) = loaded.iter().find(|t| t.id == thread) else { return Err(Held::Unknown) };
        let children = working_descendants(&loaded, thread);
        let mut running = Vec::new();
        let mut refused = false;
        for id in std::iter::once(thread).chain(children.iter().copied()) {
            self.check_empty_queue(home, id)?;
            let status = loaded.iter().find(|t| t.id == id).and_then(|t| t.status.as_deref());
            match status {
                Some("idle") if id == parent.id && observed.is_none() => {}
                Some("idle" | "active") => {
                    let turn = self.read_running_turn(home, id).map_err(|e| {
                        lx_warn!("peerbus.move.interrupt_failed", &e.to_string(), sid = sid, thread = id.to_string());
                        Held::Unknown
                    })?;
                    if let Some(turn) = turn {
                        running.push((id, turn));
                    } else if status == Some("active") {
                        return Err(Held::Unknown);
                    }
                }
                Some("systemError") if id == thread => {
                    let page = self.latest_turn_page(home, id).map_err(|_| Held::Unknown)?;
                    refused = page.get("data").and_then(|data| data.arr().first()).is_some_and(|turn| {
                        turn.str_at("status") == Some("failed") && super::super::refusal::usage_refused(turn)
                    });
                    if !refused {
                        return Err(Held::Unknown);
                    }
                }
                _ => return Err(Held::Unknown),
            }
        }
        lx_info!("peerbus.move.manual", &format!("active_turns={}", running.len()), sid = sid);
        for (id, turn) in &running {
            if !self.interrupt_turn(sid, home, id, turn) {
                return Err(Held::Unknown);
            }
        }
        Ok(refused || !running.is_empty())
    }

    fn check_empty_queue(&self, home: &Path, thread: &str) -> Result<(), Held> {
        match queued(home, thread) {
            Ok(0) => Ok(()),
            Ok(_) => Err(Held::Queued),
            Err(e) => {
                lx_warn!("peerbus.move.queue_unread", &e, thread = thread.to_string());
                Err(Held::Unknown)
            }
        }
    }
}
