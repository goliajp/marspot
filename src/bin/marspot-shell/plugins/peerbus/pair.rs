//! The conversation a pane's agent is in, as the agents' records name
//! it: what a helper started from that pane follows.

use std::path::{Path, PathBuf};

use marspot_proc::ProcId;
use marspot_peer::peers;
use marspot_peer::registry::{self, Entry};

use crate::observe::{Proc, Session};

/// A conversation, and the agent process in it.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::plugins) struct Conversation {
    pub agent: ProcId,
    pub id: String,
}

/// The conversation pane `sid`'s agent is in, as its record names it.
pub(in crate::plugins) fn conversation_of(sid: u64) -> Option<Conversation> {
    let obs = crate::observe::shared().fresh(crate::observe::INTERVAL);
    conversation_in(obs.session(sid)?, &peers::live_entries())
}

/// The files agent `agent`'s conversation is named in, in registry
/// directory `dir`: claude's own record, and the one marspot keeps for
/// it once it keeps one.
pub(in crate::plugins) fn record_files(dir: &Path, agent: ProcId) -> Vec<PathBuf> {
    std::iter::once(agent.pid).chain(super::records::filed_under(agent)).map(|p| registry::record_path(dir, p)).collect()
}

/// The conversation agent `agent` is in, as its own record in `dirs`
/// names it; read from those files alone, whatever is in front of its
/// pane.
pub(in crate::plugins) fn conversation_of_agent(dirs: &[PathBuf], agent: ProcId) -> Option<Conversation> {
    let filed = super::records::filed_under(agent);
    let names = |e: &Entry| e.is_live() && if e.ours { e.agent_pid == Some(agent.pid) } else { e.pid == agent.pid };
    let mut records = dirs.iter().flat_map(|d| std::iter::once(agent.pid).chain(filed).filter_map(|p| registry::read(d, p)));
    let id = records.find(names)?.session_id?;
    Some(Conversation { agent, id })
}

/// That of the agent in front of the pane: claude's own record, or the
/// one marspot keeps.
fn conversation_in(s: &Session, entries: &[Entry]) -> Option<Conversation> {
    let record = |p: &Proc| {
        let is_claude = p.name() == "claude";
        entries.iter().find(|e| if e.ours { e.agent_pid == Some(p.row.pid) } else { is_claude && e.pid == p.row.pid })
    };
    let front = s.agent(|p| record(p).is_some())?;
    Some(Conversation { agent: front.row.id(), id: record(front)?.session_id.clone()? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_conversation_of_a_pane_is_its_agents() {
        use marspot_peer::registry::Agent;
        let entry = |pid, agent: Option<Agent>, conv: &str| Entry {
            pid,
            session_id: Some(conv.into()),
            name: None,
            cwd: None,
            socket: None,
            status: None,
            proc_start: None,
            started_at_ms: None,
            features: Vec::new(),
            ours: agent.is_some(),
            class: None,
            relay: None,
            owner: None,
            agent,
            agent_pid: agent.map(|_| pid + 100),
            spool: None,
        };
        let all = [entry(5, None, "claude's"), entry(6, Some(Agent::Codex), "codex's"), entry(7, None, "a tool's")];
        let proc = |pid, name: &str| Proc { row: crate::observe::tests::row(pid, 1, name), argv: Some(vec![name.to_string()].into()) };
        let procs = || vec![proc(5, "claude"), proc(7, "vim"), proc(106, "codex")];
        let front = |front, procs| conversation_in(&crate::observe::tests::session_with(procs, front), &all).map(|c| (c.agent.pid, c.id));
        assert_eq!(front(5, procs()), Some((5, "claude's".into())));
        assert_eq!(front(106, procs()), Some((106, "codex's".into())));
        // an agent in the background is not the pane's, whatever is in front
        assert_eq!(front(0, procs()), None, "the shell");
        assert_eq!(front(7, procs()), None, "a program that is no agent");
        assert_eq!(front(0, Vec::new()), None);
    }

    /// Ours for agent `agent_pid`, filed under `relay`, made at `made_ms`.
    fn ours(relay: i32, agent_pid: i32, made_ms: i64) -> marspot_peer::registry::Record {
        use marspot_peer::envelope::Mode;
        use marspot_peer::registry::{Agent, Record, Status};
        Record {
            pid: relay,
            agent: Agent::Codex,
            agent_pid,
            relay: "/tmp/r.sock".into(),
            session_id: "thread-1".into(),
            cwd: "/tmp".into(),
            started_at_ms: made_ms,
            proc_start: marspot_peer::proc::lstart(relay).unwrap(),
            version: String::new(),
            name: "x".into(),
            name_since_ms: made_ms,
            socket: "/tmp/cc-socks/x.sock".into(),
            status: Status::Idle,
            class: Mode::Bypass,
            owner: "/tmp/owner".into(),
            spool: None,
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("marspot-agent-records-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Read from the agent's own records alone: claude's under its pid,
    /// ours under its relay's, once written.
    #[test]
    fn the_conversation_of_an_agent_is_its_own_records() {
        let dir = temp_dir("own");
        let me = marspot_proc::proc_id(std::process::id() as i32).unwrap();
        let relay = std::os::unix::process::parent_id() as i32;
        assert_eq!(record_files(&dir, me), vec![registry::record_path(&dir, me.pid)]);
        assert_eq!(conversation_of_agent(std::slice::from_ref(&dir), me), None);
        let r = ours(relay, me.pid, super::super::records::now_ms());
        super::super::records::write_record(std::slice::from_ref(&dir), &r);
        assert_eq!(record_files(&dir, me), vec![registry::record_path(&dir, me.pid), registry::record_path(&dir, relay)]);
        let found = conversation_of_agent(std::slice::from_ref(&dir), me);
        assert_eq!(found, Some(Conversation { agent: me, id: "thread-1".into() }));
        let other = marspot_proc::ProcId { pid: relay, start_us: 0 };
        assert_eq!(conversation_of_agent(std::slice::from_ref(&dir), other), None, "a relay is no agent");
        // the table outlives the test: what it filed goes with it
        super::super::records::unfile(&r);
        assert_eq!(super::super::records::filed_under(me), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A pid reused before the binding of the process that had it is
    /// undone: that binding's record is not the new process's.
    #[test]
    fn a_record_made_before_the_agent_started_is_not_its() {
        let dir = temp_dir("reused");
        // not this process: the table is the whole test binary's, and the
        // test above files a record under this pid
        let me = marspot_proc::proc_id(std::process::id() as i32).unwrap();
        let agent = marspot_proc::ProcId { pid: i32::MAX - 7, start_us: me.start_us };
        let relay = std::os::unix::process::parent_id() as i32;
        let earlier = (agent.start_us / 1000) as i64 - 1;
        let r = ours(relay, agent.pid, earlier);
        super::super::records::write_record(std::slice::from_ref(&dir), &r);
        assert_eq!(record_files(&dir, agent), vec![registry::record_path(&dir, agent.pid)]);
        assert_eq!(conversation_of_agent(std::slice::from_ref(&dir), agent), None);
        let before = ProcId { start_us: agent.start_us - 1000, ..agent };
        assert_eq!(record_files(&dir, before), vec![registry::record_path(&dir, agent.pid), registry::record_path(&dir, relay)], "of one started before it was made");
        super::super::records::unfile(&r);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
