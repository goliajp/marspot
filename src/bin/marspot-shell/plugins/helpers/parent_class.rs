//! The permission class of the agent in front of a helper's parent
//! pane, as it runs now.  None when it cannot be told: no agent there,
//! no live record of it, or nothing in the record says.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use marspot_adapters::claude::permission::{mode_in, mode_shown};
use marspot_agent::types::class::{Class, shown_over};
use marspot_peer::envelope::Mode;
use marspot_peer::registry;

use crate::observe::Proc;

/// How much of a claude transcript's end is read for its mode: claude
/// writes the mode with every prompt, so the last is near the end.
const TAIL_BYTES: u64 = 256 * 1024;

/// A parent's class and how it was read, for the log.
pub(in crate::plugins::helpers) struct Reading {
    pub class: Option<Mode>,
    pub how: String,
}

/// The class of `front`, the program in front of parent pane `sid`.  A
/// Codex, Gemini or Kimi session's comes from the record marspot keeps
/// for it.  A claude session's comes from its transcript and its screen:
/// claude writes a switch of mode to its transcript only with the next
/// prompt, while its status line shows it at once.
pub(in crate::plugins::helpers) fn of_front(front: &Proc, sid: u64) -> Reading {
    of_front_in(&registry::default_dirs(), front, sid)
}

/// [`of_front`] over the registry directories `dirs`.  A front that has
/// exited since it was seen has no class: an agent's record outlives it
/// until its relay notices, and would still name the class it ran in.
fn of_front_in(dirs: &[PathBuf], front: &Proc, sid: u64) -> Reading {
    let pid = front.row.pid;
    let unread = |why: &str| Reading { class: None, how: format!("front={} pid={pid} {why}", front.name()) };
    if marspot_proc::proc_row(pid).is_none_or(|now| now.start_us != front.row.start_us) {
        return unread("exited");
    }
    for dir in dirs {
        for e in registry::list_live(dir) {
            if e.ours && e.agent_pid == Some(pid) {
                return Reading { class: e.class, how: format!("front={} pid={pid} by=record", front.name()) };
            }
            if !e.ours && e.pid == pid && front.name() == "claude" {
                // the registry's config dir, where its transcripts are
                let (Some(config), Some(uuid)) = (dir.parent(), e.session_id.as_deref()) else {
                    return unread("record without a session");
                };
                let written = claude_class(config, uuid);
                let shown = marspot::pane_read::screen(sid, 0).ok().as_deref().and_then(mode_shown);
                let class = shown_over(written, shown).map(mode);
                return Reading { class, how: format!("front=claude pid={pid} written={} shown={}", named(written), named(shown)) };
            }
        }
    }
    unread("no record")
}

fn named(c: Option<Class>) -> &'static str {
    c.map_or("-", |c| mode(c).as_str())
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
    use marspot_peer::control::AgentKind;

    const BYPASS_WRITTEN: &str = "{\"type\":\"permission-mode\",\"permissionMode\":\"bypassPermissions\",\"sessionId\":\"s\"}\n";

    /// The flags a claude helper gets left to its parent's class, from
    /// the parent's transcript end `tail` and its screen.
    fn helper_flags(tail: &str, screen: &str) -> String {
        let class = shown_over(mode_in(tail), mode_shown(screen)).map(mode);
        let (own, _) = crate::plugins::helpers::launch::modes::own_flags(AgentKind::Claude, "auto", class).unwrap();
        own.join(" ")
    }

    /// Claude at work with its output filling the pane down past the
    /// rows read, as at 17:00:46 on 2026-12-10: no input box, no status
    /// line, a task list under the spinner.
    fn busy_without_footer() -> String {
        let mut s = String::from("⏺ Bash(cargo test -p marspot-agent)\n  ⎿  running 214 tests\n");
        for i in 0..20 {
            s += &format!("     test sched::drive::case_{i} ... ok\n");
        }
        s += "\n✻ Cogitating… (2m 14s · ↓ 3.1k tokens · esc to interrupt)\n  ⎿  ☒ read the planner\n     ☐ write the test\n     ☐ run it on the runner\n     ☐ commit\n\n";
        s
    }

    /// Claude's input box and the status line under it.
    fn with_footer(status: &str) -> String {
        let rule = "─".repeat(72);
        format!("⏺ Read 3 files\n\n✻ Working… (12s · esc to interrupt)\n\n{rule}\n❯ \n{rule}\n  {status}\n")
    }

    #[test]
    fn helpers_parent_class_of_a_busy_bypass_parent_without_footer_is_bypass() {
        assert_eq!(mode_shown(&busy_without_footer()), None, "nothing to read on screen");
        assert_eq!(helper_flags(BYPASS_WRITTEN, &busy_without_footer()), "--permission-mode bypassPermissions");
        let shown = with_footer("⏵⏵ bypass permissions on (shift+tab to cycle) · esc to interrupt");
        assert_eq!(helper_flags(BYPASS_WRITTEN, &shown), "--permission-mode bypassPermissions");
    }

    /// A switch to the default mode shows on screen before the
    /// transcript has it: the screen wins.
    #[test]
    fn helpers_parent_class_with_a_default_footer_is_prompting_over_a_bypass_transcript() {
        assert_eq!(helper_flags(BYPASS_WRITTEN, &with_footer("? for shortcuts")), "--permission-mode default");
        assert_eq!(helper_flags(BYPASS_WRITTEN, &with_footer("⏸ manual mode on · esc to interrupt")), "--permission-mode default");
    }

    /// A suggestion list or a notice in the status line's place hides
    /// the bypass mode: the transcript's class stands.
    #[test]
    fn helpers_parent_class_with_rows_over_the_status_line_is_the_transcripts() {
        let suggestions = with_footer("/model                 Set the AI model for Claude Code\n  /mcp                   Manage MCP servers");
        assert_eq!(helper_flags(BYPASS_WRITTEN, &suggestions), "--permission-mode bypassPermissions");
        assert_eq!(helper_flags(BYPASS_WRITTEN, &with_footer("Press Ctrl-C again to exit")), "--permission-mode bypassPermissions");
    }

    #[test]
    fn helpers_parent_class_without_transcript_or_footer_is_prompting() {
        assert_eq!(helper_flags("", &busy_without_footer()), "--permission-mode default");
        assert_eq!(helper_flags("{\"type\":\"user\"}\n", ""), "--permission-mode default");
    }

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
        assert_eq!(of_front_in(&dirs, &front, 0).class, Some(Mode::Bypass), "running");
        agent.kill().unwrap();
        agent.wait().unwrap();
        assert!(registry::list_live(&dir).iter().any(|e| e.agent_pid == Some(front.row.pid)), "the record outlives it");
        assert_eq!(of_front_in(&dirs, &front, 0).class, None, "exited");
        std::fs::remove_dir_all(&dir).unwrap();
    }

}
