//! Events set aside while the worker waits on an app-server call, with
//! a cap.  At the cap something must give, and it is never a message:
//! the oldest event that can be had again goes first.  A Codex note
//! dropped means a turn may have started or ended unheard, so the
//! threads of that home are read back once more (`reconcile_codex`,
//! `read_unheard_ends`); a pass or a check is run again anyway.  Only
//! a stash made all of messages turns the new one away, and says so: a message the record
//! holds is tried again by the record, any other gets a full-queue
//! receipt.  Nothing else is dropped: a subscription is taken at once,
//! an idle notice goes to the pane's record, and the end of the worker,
//! of a connection or a move is kept past the cap.

use marspot_peer::frame::{DropReason, Receipt};
use marspot_term::lx_warn;

use super::deliver;
use super::worker::{Event, Worker, MAX_STASH};

/// Whether `ev` can go: it is had again later, or a newer one like it
/// is already waiting.
fn can_go(ev: &Event, later: &[&Event]) -> bool {
    match ev {
        Event::Rpc { .. } | Event::Names | Event::Reconcile | Event::MoveEnded => true,
        Event::Gemini(_) => later.iter().any(|e| matches!(e, Event::Gemini(_))),
        Event::Kimi(_) => later.iter().any(|e| matches!(e, Event::Kimi(_))),
        _ => false,
    }
}

impl Worker {
    pub(super) fn set_aside(&mut self, ev: Event) {
        if self.stash.len() >= MAX_STASH && !self.make_room() {
            return self.turn_away(ev);
        }
        self.stash.push_back(ev);
    }

    /// Drop the oldest event that can go; false when none can.
    fn make_room(&mut self) -> bool {
        let all: Vec<&Event> = self.stash.iter().collect();
        let Some(i) = (0..all.len()).find(|&i| can_go(all[i], &all[i + 1..])) else { return false };
        let gone = self.stash.remove(i).expect("found above");
        lx_warn!("peerbus.stash.full", "dropped an event set aside during a call that can be had again");
        if let Event::Rpc { home, .. } = gone {
            // what it said is read back from the thread itself
            self.bindings.values_mut().filter(|b| b.home == home).for_each(|b| {
                b.reconciled = false;
                b.turns.ends_read = false;
            });
        }
        true
    }

    fn turn_away(&mut self, ev: Event) {
        let (key, frame) = match ev {
            Event::Inbound { key, frame, .. } => (key, frame),
            // only touches what this side holds, so it is safe mid-call
            Event::Subscribe { key, from, msg_id } => return self.subscribe(key, from, msg_id),
            Event::Notice { key, from, state, finished_at } => return self.notice_by_record(key, &from, &state, finished_at),
            // one per worker, per connection, per move a person asked
            // for: these pass the cap by few, and none can be had again
            Event::Stop | Event::RpcClosed { .. } | Event::Move(_) => return self.stash.push_back(ev),
            _ => {
                lx_warn!("peerbus.stash.full", "turned away an event: the stash holds nothing but messages");
                return;
            }
        };
        let sid = self.bindings.iter().map(|(s, b)| (*s, b.key, &b.inbox)).chain(self.gemini.iter().map(|(s, g)| (*s, g.key, &g.inbox))).find(|(_, k, _)| *k == key);
        let Some((sid, _, inbox)) = sid else { return };
        let (relay, address) = (inbox.relay.clone(), format!("uds:{}", inbox.path.display()));
        lx_warn!("peerbus.stash.full", "turned away a message: the stash holds nothing but messages", sid = sid);
        let reason = "the recipient's marspot is behind on its messages";
        if let Some(id) = frame.msg_id.as_deref().filter(|_| self.pane_address(sid).is_some()) {
            self.codex_hand_failed(sid, id, reason);
        } else if let Some(to) = deliver::reply_address(&frame) {
            deliver::send_receipt(&relay, &to, &address, Receipt::Dropped(DropReason::QueueFull), frame.msg_id.as_deref(), reason);
        }
    }

    /// An idle notice for a session here that cannot be set aside: the
    /// pane's record takes it and hands it over when the session can.
    fn notice_by_record(&mut self, key: u64, from: &str, state: &str, finished_at: Option<i64>) {
        let sid = self.bindings.iter().map(|(s, b)| (*s, b.key)).chain(self.gemini.iter().map(|(s, g)| (*s, g.key))).find(|(_, k)| *k == key).map(|(s, _)| s);
        let Some(sid) = sid else { return };
        let Some(text) = super::idle::notice_text(sid, from, state, finished_at) else { return };
        if !self.notice_to_record(sid, &text) {
            lx_warn!("peerbus.stash.full", "an idle notice found neither room nor a record to take it", sid = sid);
        }
    }
}

#[cfg(test)]
#[path = "stash_tests.rs"]
mod tests;
