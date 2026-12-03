//! Kimi panes as peers.  The record, the inbox and the waiting mail
//! are the ones a Gemini pane gets (`gemini_bind`); two things differ.
//!
//! Kimi's own record says when a turn starts and ends, so a Kimi
//! pane's registry record carries a status, offers the idle notice,
//! and the notice is sent when the session next goes idle.
//!
//! And mail reaches a Kimi session at two moments only: when the user
//! submits a prompt, and when a turn is about to end.  An idle session
//! has neither, so the kimi plugin types one fixed line into an idle
//! pane that has mail (`mail_waiting`); the prompt that makes is what
//! the hook then puts the mail in front of.

use marspot_term::id_hash::IdMap;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

use marspot_peer::envelope::Mode;
use marspot_peer::frame::{self, IdleState};
use marspot_peer::registry::{self, Agent, Status};
use marspot_term::lx_warn;

use super::gemini_bind::GeminiBinding;
use super::idle::{MAX_SUBS, QUIET_FOR};
use super::worker::{now_ms, write_record, Worker};
use crate::plugins::{gemini, kimi};

static SPOOLS: Mutex<Option<IdMap<u64, PathBuf>>> = Mutex::new(None);

/// The file the mail waiting for the Kimi session in pane `sid` is in.
/// The hook removes it when it takes the mail, so what arrives later is
/// in another one.
pub(crate) type Waiting = (u64, std::time::SystemTime);

/// The mail waiting for the Kimi session in pane `sid`.  One `stat`.
pub(crate) fn mail_waiting(sid: u64) -> Option<Waiting> {
    let path = SPOOLS.lock().unwrap().as_ref().and_then(|m| m.get(&sid).cloned());
    path.and_then(|p| waiting(&p))
}

fn waiting(spool: &std::path::Path) -> Option<Waiting> {
    let m = std::fs::metadata(spool).ok().filter(|m| m.len() > 0)?;
    Some((m.ino(), m.created().ok()?))
}

impl GeminiBinding {
    /// Tell every subscriber how the session ended up; each
    /// subscription is good for one notice.
    pub(super) fn notify(&mut self, state: IdleState) {
        let from = format!("uds:{}", self.inbox.path.display());
        for (to, orig) in self.subs.drain(..) {
            let line = frame::idle_notice_line(&orig, state, now_ms(), &from, self.class.as_str(), &marspot_peer::rand::uuid_v4());
            let session = format!("{} {}", self.record.session_id, state.as_str());
            super::notice_mail::idle_notice(&self.inbox.relay, &to, &orig, &line, &session);
        }
    }
}

impl Worker {
    /// Bring the Kimi bindings in line with the panes, and each
    /// record's status with its session.
    pub(super) fn apply_kimi(&mut self, peers: &kimi::Peers) {
        let shaped = gemini::Peers {
            bound: peers
                .bound
                .iter()
                .map(|p| gemini::Peer { sid: p.sid, gemini: p.kimi, session: p.session.clone(), cwd: p.cwd.clone() })
                .collect(),
            all_known: peers.all_known,
            unbound: Vec::new(),
        };
        self.kimi_waiting = peers.unbound.clone();
        let class = |p: &gemini::Peer| peers.bound.iter().find(|k| k.sid == p.sid).map_or(Mode::Prompting, |k| k.class);
        self.apply_spooled(Agent::Kimi, &shaped, class);
        for p in &peers.bound {
            let Some(g) = self.gemini.get_mut(&p.sid).filter(|g| g.record.agent == Agent::Kimi) else { continue };
            // a turn shorter than the plugin's tick is never seen
            // running; the number of the last ended turn still moves
            let turn_ended = p.status == Status::Idle && (g.record.status != Status::Idle || p.ended != g.ended);
            g.ended = p.ended;
            if g.record.status != p.status || g.class != p.class {
                g.class = p.class;
                g.record.class = p.class;
                g.record.status = p.status;
                write_record(&registry::default_dirs(), &g.record);
            }
            // with mail waiting the pane is about to be woken for it,
            // and the turn that follows ends in a notice of its own
            if turn_ended && waiting(&g.spool).is_none() {
                g.notify(IdleState::Idle);
            }
        }
        let spools = self.gemini.iter().filter(|(_, g)| g.record.agent == Agent::Kimi).map(|(sid, g)| (*sid, g.spool.clone()));
        *SPOOLS.lock().unwrap() = Some(spools.collect());
    }

    /// `notify_when_idle` sent to a Kimi inbox.
    pub(super) fn subscribe_kimi(&mut self, sid: u64, from: String, msg_id: String) {
        let Some(g) = self.gemini.get_mut(&sid) else { return };
        if g.subs.len() >= MAX_SUBS {
            lx_warn!("peerbus.subscribe.full", "idle subscription refused: too many held", sid = sid);
            return;
        }
        g.subs.retain(|(to, _)| *to != from);
        g.subs.push((from, msg_id));
        // Idle now: look again shortly, as for Codex.  The message a
        // subscription usually comes with may still be on its way.
        if g.record.status == Status::Idle {
            self.idle_checks.push((sid, Instant::now() + QUIET_FOR));
        }
    }

    /// A subscription placed while the Kimi session was idle, whose
    /// wait is over: still idle with no mail waiting means no turn is
    /// coming.
    pub(super) fn kimi_quiet(&mut self, sid: u64) {
        if let Some(g) = self.gemini.get_mut(&sid).filter(|g| g.record.agent == Agent::Kimi)
            && g.record.status == Status::Idle
            && waiting(&g.spool).is_none()
        {
            g.notify(IdleState::Idle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mail_waits_while_the_file_holds_something() {
        let d = std::env::temp_dir().join(format!("pb-kimi-{}", marspot_peer::rand::hex(6)));
        std::fs::create_dir_all(&d).unwrap();
        let spool = marspot_peer::spool::path_for(&d, "session_1");
        assert_eq!(waiting(&spool), None, "no file, no mail");
        marspot_peer::spool::append(&spool, "hello", 4).unwrap();
        let first = waiting(&spool);
        assert!(first.is_some());
        marspot_peer::spool::append(&spool, "again", 4).unwrap();
        assert_eq!(waiting(&spool), first, "more in the same inbox, for which the pane was woken");
        assert_eq!(marspot_peer::spool::take(&spool).len(), 2);
        assert_eq!(waiting(&spool), None, "taken by the hook");
        marspot_peer::spool::append(&spool, "later", 4).unwrap();
        assert!(waiting(&spool).is_some_and(|w| Some(w) != first), "a pane nobody looked at in between has to be woken again");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
