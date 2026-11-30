//! The permission class of the agent in front of a helper's parent
//! pane, as it runs now.  None when it cannot be told: no agent there,
//! no live record of it, or nothing in the record says.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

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
    if marspot::pidtree::proc_row(pid).is_none_or(|now| now.start_us != front.row.start_us) {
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
                let shown = marspot::pane_read::screen(sid, 0).ok().as_deref().and_then(claude_mode_shown);
                return lower(written, shown);
            }
        }
    }
    None
}

fn claude_class(config: &Path, uuid: &str) -> Option<Mode> {
    let path = crate::plugins::handoff::history::claude_transcript(config, uuid)?;
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    f.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES))).ok()?;
    let mut raw = Vec::new();
    f.read_to_end(&mut raw).ok()?;
    claude_mode_in(&String::from_utf8_lossy(&raw))
}

/// The class the last `permissionMode` field in `tail` names: bypass
/// for `bypassPermissions` only.  The same words inside a message are
/// escaped and do not match.
pub(in crate::plugins::helpers) fn claude_mode_in(tail: &str) -> Option<Mode> {
    const KEY: &str = "\"permissionMode\":\"";
    let at = tail.rfind(KEY)? + KEY.len();
    let mode = &tail[at..at + tail[at..].find('"')?];
    Some(if mode == "bypassPermissions" { Mode::Bypass } else { Mode::Prompting })
}

/// The class claude's status line on `screen` shows: `⏵⏵ bypass
/// permissions on` is the bypass class, any other mode it names (auto,
/// manual, accept edits, plan) the prompting one.  None when no status
/// line is among the last rows, as under a dialog.
pub(in crate::plugins::helpers) fn claude_mode_shown(screen: &str) -> Option<Mode> {
    const ROWS: usize = 8;
    let rows = screen.lines().rev().filter(|r| !r.trim().is_empty()).take(ROWS);
    rows.map(str::trim).find_map(|r| {
        let mode = r.strip_prefix("⏵⏵ ").or_else(|| r.strip_prefix("⏸ "))?;
        let named = mode.split(" · ").next()?.split(" (").next()?;
        named.ends_with(" on").then(|| if named == "bypass permissions on" { Mode::Bypass } else { Mode::Prompting })
    })
}

/// The lower of two readings of a class: bypass only when both say so;
/// one that cannot be read counts as lowest of all.
pub(in crate::plugins::helpers) fn lower(a: Option<Mode>, b: Option<Mode>) -> Option<Mode> {
    match (a, b) {
        (Some(Mode::Prompting), _) | (_, Some(Mode::Prompting)) => Some(Mode::Prompting),
        (Some(Mode::Bypass), Some(Mode::Bypass)) => Some(Mode::Bypass),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers_parent_class_is_the_last_mode_claude_wrote() {
        let line = |m: &str| format!("{{\"type\":\"permission-mode\",\"permissionMode\":\"{m}\",\"sessionId\":\"s\"}}\n");
        assert_eq!(claude_mode_in(&line("bypassPermissions")), Some(Mode::Bypass));
        assert_eq!(claude_mode_in(&(line("bypassPermissions") + &line("default"))), Some(Mode::Prompting), "switched since");
        assert_eq!(claude_mode_in(&(line("acceptEdits") + &line("bypassPermissions"))), Some(Mode::Bypass));
        assert_eq!(claude_mode_in(&line("plan")), Some(Mode::Prompting));
        assert_eq!(claude_mode_in("{\"type\":\"user\"}\n"), None, "nothing said");
        // quoted inside a message, the field is escaped
        let quoted = "{\"type\":\"user\",\"text\":\"\\\"permissionMode\\\":\\\"bypassPermissions\\\"\"}\n";
        assert_eq!(claude_mode_in(&(line("default") + quoted)), Some(Mode::Prompting));
    }

    /// Status lines as claude draws them; a switch shows there at once.
    #[test]
    fn helpers_parent_class_from_claudes_status_line() {
        let screen = |status: &str| format!("● Done.\n\n{}\n❯ \n{}\n  {status}\n", "─".repeat(40), "─".repeat(40));
        assert_eq!(claude_mode_shown(&screen("⏵⏵ bypass permissions on (shift+tab to cycle) · esc to interrupt · ← 2 agents")), Some(Mode::Bypass));
        for other in ["⏵⏵ auto mode on (shift+tab to cycle)", "⏸ manual mode on · esc to interrupt", "⏵⏵ accept edits on (shift+tab to cycle)", "⏸ plan mode on (shift+tab to cycle)"] {
            assert_eq!(claude_mode_shown(&screen(other)), Some(Mode::Prompting), "{other}");
        }
        assert_eq!(claude_mode_shown("● Done.\n❯ 1. Yes\n  2. No\n"), None, "no status line");
        // the words in the transcript above are not its status line
        let quoted = format!("  ⏵⏵ bypass permissions on (shift+tab to cycle)\n{}", "text\n".repeat(10));
        assert_eq!(claude_mode_shown(&quoted), None);
    }

    /// A Codex that quit is still the front of the last observation,
    /// and its record is still live until its relay goes: no class.
    #[test]
    fn helpers_parent_class_of_a_front_that_exited_is_unknown() {
        use marspot_peer::registry::{Agent, Record, Status};
        let dir = std::env::temp_dir().join(format!("marspot-parent-class-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut agent = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let front = Proc { row: marspot::pidtree::proc_row(agent.id() as i32).unwrap(), argv: None };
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

    /// The transcript says bypass; a switch since shows only on screen.
    #[test]
    fn helpers_parent_class_takes_the_lower_reading() {
        use Mode::{Bypass, Prompting};
        assert_eq!(lower(Some(Bypass), Some(Bypass)), Some(Bypass));
        assert_eq!(lower(Some(Bypass), Some(Prompting)), Some(Prompting), "switched down mid-turn");
        assert_eq!(lower(Some(Prompting), Some(Bypass)), Some(Prompting));
        assert_eq!(lower(Some(Bypass), None), None, "screen unread");
        assert_eq!(lower(None, Some(Bypass)), None);
        assert_eq!(lower(None, Some(Prompting)), Some(Prompting));
    }
}
