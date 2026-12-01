//! The registry record a Gemini or Kimi pane's session gets
//! (`gemini_bind`).

use marspot_peer::envelope::Mode;
use marspot_peer::registry::{Agent, Record, Status};

use crate::plugins::gemini::Peer;

/// The sockets and files of one binding, as the record names them.
pub(super) struct Endpoint {
    pub(super) relay_pid: i32,
    pub(super) proc_start: String,
    pub(super) socket: String,
    pub(super) relay: String,
    pub(super) spool: String,
}

/// The record for the Gemini session of `p`.
pub(super) fn record_for(p: &Peer, at: Endpoint, name: String, class: Mode, owner: &str, now: i64) -> Record {
    Record {
        pid: at.relay_pid,
        agent: Agent::Gemini,
        agent_pid: p.gemini.pid,
        relay: at.relay,
        session_id: p.session.clone(),
        cwd: p.cwd.clone(),
        started_at_ms: now,
        proc_start: at.proc_start,
        version: String::new(),
        name,
        name_since_ms: now,
        socket: at.socket,
        status: Status::Unknown,
        class,
        owner: owner.to_string(),
        spool: Some(at.spool),
    }
}
