//! The permission class of the agent in front of a helper's parent
//! pane, as it runs now.  None when it cannot be told: no agent there,
//! no live record of it, or nothing in the record says.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use marspot_adapters::claude::permission::{mode_in, mode_shown};
use marspot_agent::types::class::{Class, lower};
use marspot_peer::envelope::Mode;
use marspot_peer::registry;

use crate::observe::Proc;

/// How much of a claude transcript's end is read for its mode: claude
/// writes the mode with every prompt, so the last is near the end.
const TAIL_BYTES: u64 = 256 * 1024;

/// The class of `front`, the program in front of parent pane `sid`.  A
/// Codex, Gemini or Kimi session's comes from the record marspot keeps
/// for it.  A claude session's is the lower of what its transcript and
/// its screen say: claude writes a switch of mode to its transcript only
/// with the next prompt, while its status line shows it at once.
pub(in crate::plugins::helpers) fn of_front(front: &Proc, sid: u64) -> Option<Mode> {
    of_front_in(&registry::default_dirs(), front, sid)
}

/// [`of_front`] over the registry directories `dirs`.  A front that has
/// exited since it was seen has no class: an agent's record outlives it
/// until its relay notices, and would still name the class it ran in.
fn of_front_in(dirs: &[PathBuf], front: &Proc, sid: u64) -> Option<Mode> {
    let pid = front.row.pid;
    if marspot_proc::proc_row(pid).is_none_or(|now| now.start_us != front.row.start_us) {
        return None;
    }
    for dir in dirs {
        for e in registry::list_live(dir) {
            if e.ours && e.agent_pid == Some(pid) {
                return e.class;
            }
            if !e.ours && e.pid == pid && front.name() == "claude" {
                // the registry's config dir, where its transcripts are
                let written = claude_class(dir.parent()?, e.session_id.as_deref()?);
                let shown = marspot::pane_read::screen(sid, 0).ok().as_deref().and_then(mode_shown);
                return lower(written, shown).map(mode);
            }
        }
    }
    None
}

fn claude_class(config: &Path, uuid: &str) -> Option<Class> {
    let path = crate::plugins::handoff::history::claude_transcript(config, uuid)?;
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES))).ok()?;
    let mut raw = Vec::new();
    f.read_to_end(&mut raw).ok()?;
    mode_in(&String::from_utf8_lossy(&raw))
}

/// The peer bus's name for a class an adapter read.
fn mode(class: Class) -> Mode {
    match class {
        Class::Bypass => Mode::Bypass,
        Class::Prompting => Mode::Prompting,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Codex that quit is still the front of the last observation,
    /// and its record is still live until its relay goes: no class.
    #[test]
    fn helpers_parent_class_of_a_front_that_exited_is_unknown() {
        use marspot_peer::registry::{Agent, Record, Status};
        let dir = std::env::temp_dir().join(format!("marspot-parent-class-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut agent = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let front = Proc { row: marspot_proc::proc_row(agent.id() as i32).unwrap(), argv: None };
        let me = std::process::id() as i32;
        let rec = Record {
            pid: me,
            agent: Agent::Codex,
            agent_pid: front.row.pid,
            relay: String::new(),
            session_id: "t".into(),
            cwd: "/".into(),
            started_at_ms: 0,
            proc_start: marspot_peer::proc::lstart(me).unwrap(),
            version: String::new(),
            name: "t".into(),
            name_since_ms: 0,
            socket: String::new(),
            status: Status::Unknown,
            class: Mode::Bypass,
            owner: "t".into(),
            spool: None,
        };
        registry::write(&dir, &rec, 0).unwrap();
        let dirs = [dir.clone()];
        assert_eq!(of_front_in(&dirs, &front, 0), Some(Mode::Bypass), "running");
        agent.kill().unwrap();
        agent.wait().unwrap();
        assert!(registry::list_live(&dir).iter().any(|e| e.agent_pid == Some(front.row.pid)), "the record outlives it");
        assert_eq!(of_front_in(&dirs, &front, 0), None, "exited");
        std::fs::remove_dir_all(&dir).unwrap();
    }

}
