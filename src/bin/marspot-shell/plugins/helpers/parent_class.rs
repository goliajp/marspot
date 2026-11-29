//! The permission class of the agent in front of a helper's parent
//! pane, as it runs now.  None when it cannot be told: no agent there,
//! no live record of it, or nothing in the record says.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use marspot_peer::envelope::Mode;
use marspot_peer::registry;

use crate::observe::Proc;

/// How much of a claude transcript's end is read for its mode: claude
/// writes the mode with every prompt, so the last is near the end.
const TAIL_BYTES: u64 = 256 * 1024;

/// The class of `front`, the program in front of the parent pane.  A
/// Codex, Gemini or Kimi session's comes from the record marspot keeps
/// for it; a claude session's from its transcript, where claude writes
/// the mode it runs in, switches included.
pub(in crate::plugins::helpers) fn of_front(front: &Proc) -> Option<Mode> {
    let pid = front.row.pid;
    for dir in registry::default_dirs() {
        for e in registry::list_live(&dir) {
            if e.ours && e.agent_pid == Some(pid) {
                return e.class;
            }
            if !e.ours && e.pid == pid && front.name() == "claude" {
                // the registry's config dir, where its transcripts are
                return claude_class(dir.parent()?, e.session_id.as_deref()?);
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
pub(super) fn claude_mode_in(tail: &str) -> Option<Mode> {
    const KEY: &str = "\"permissionMode\":\"";
    let at = tail.rfind(KEY)? + KEY.len();
    let mode = &tail[at..at + tail[at..].find('"')?];
    Some(if mode == "bypassPermissions" { Mode::Bypass } else { Mode::Prompting })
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

    /// Mode `auto` per agent and parent class: the flags the helper runs
    /// with, the class it is reported in, and whether its questions go
    /// by the result file to a claude parent.
    #[test]
    fn helpers_auto_mode_follows_the_parent_class() {
        use super::super::{auto_class, by_result, mode_flags};
        use marspot_peer::control::AgentKind::{Codex, Gemini, Kimi};
        let dir = Path::new("/st/helpers/7");
        let own = |agent, parent| {
            let f = mode_flags(agent, "auto", dir, parent).unwrap();
            // the mode's own words, before the directory ones
            f.into_iter().take_while(|w| w != "--add-dir" && w != "--skip-trust").collect::<Vec<_>>().join(" ")
        };
        for parent in [Some(Mode::Prompting), None] {
            assert_eq!(own(Codex, parent), "-a never -s workspace-write", "{parent:?}");
            assert_eq!(auto_class(Codex, parent), Mode::Prompting);
        }
        assert_eq!(own(Codex, Some(Mode::Bypass)), "-a never -s danger-full-access");
        assert_eq!(auto_class(Codex, Some(Mode::Bypass)), Mode::Bypass);
        for parent in [Some(Mode::Bypass), Some(Mode::Prompting), None] {
            assert_eq!((own(Gemini, parent).as_str(), auto_class(Gemini, parent)), ("--approval-mode yolo", Mode::Bypass));
            assert_eq!((own(Kimi, parent).as_str(), auto_class(Kimi, parent)), ("--auto", Mode::Bypass));
        }
        // the result file only where the classes differ or are not known
        for agent in [Codex, Gemini, Kimi] {
            assert!(!by_result("claude", agent, "auto", Some(Mode::Bypass)), "{agent:?}");
            assert!(by_result("claude", agent, "auto", None) && by_result("claude", agent, "ask", Some(Mode::Bypass)));
        }
        assert!(!by_result("claude", Codex, "auto", Some(Mode::Prompting)), "both prompt");
        assert!(by_result("claude", Gemini, "auto", Some(Mode::Prompting)) && by_result("claude", Kimi, "auto", Some(Mode::Prompting)));
    }
}
