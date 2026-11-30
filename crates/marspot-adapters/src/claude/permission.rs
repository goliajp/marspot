//! Claude's permission prompt and permission class, as its screen and
//! its record show them.

use marspot_agent::types::Class;

/// Whether `prompt`, the prompt at the bottom of a screen whose choices
/// wait for an answer, is claude's own permission prompt: "Do you want
/// to …?" over a first choice of "Yes".  A question claude asks the user
/// draws the same frame with other choices, and is not one.
pub fn asks(prompt: &str) -> bool {
    let bare = |r: &str| r.trim_matches(|c: char| c.is_whitespace() || matches!(c, '│' | '❯' | '›' | '>')).to_string();
    let rows: Vec<String> = prompt.lines().map(bare).collect();
    rows.iter().any(|r| r.starts_with("Do you want to ") && r.ends_with('?')) && rows.iter().any(|r| r == "1. Yes")
}

/// The class the last `permissionMode` field in `tail`, the end of a
/// record file, names: bypass for `bypassPermissions` only.  The same
/// words inside a message are escaped and do not match.
pub fn mode_in(tail: &str) -> Option<Class> {
    const KEY: &str = "\"permissionMode\":\"";
    let at = tail.rfind(KEY)? + KEY.len();
    let mode = &tail[at..at + tail[at..].find('"')?];
    Some(if mode == "bypassPermissions" { Class::Bypass } else { Class::Prompting })
}

/// The class claude's status line on `screen` shows: `⏵⏵ bypass
/// permissions on` is the bypass class, any other mode it names (auto,
/// manual, accept edits, plan) the prompting one.  None when no status
/// line is among the last rows, as under a dialog.
pub fn mode_shown(screen: &str) -> Option<Class> {
    const ROWS: usize = 8;
    let rows = screen.lines().rev().filter(|r| !r.trim().is_empty()).take(ROWS);
    rows.map(str::trim).find_map(|r| {
        let mode = r.strip_prefix("⏵⏵ ").or_else(|| r.strip_prefix("⏸ "))?;
        let named = mode.split(" · ").next()?.split(" (").next()?;
        named.ends_with(" on").then(|| if named == "bypass permissions on" { Class::Bypass } else { Class::Prompting })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_class_is_the_last_mode_written() {
        let line = |m: &str| format!("{{\"type\":\"permission-mode\",\"permissionMode\":\"{m}\",\"sessionId\":\"s\"}}\n");
        assert_eq!(mode_in(&line("bypassPermissions")), Some(Class::Bypass));
        assert_eq!(mode_in(&(line("bypassPermissions") + &line("default"))), Some(Class::Prompting), "switched since");
        assert_eq!(mode_in(&(line("acceptEdits") + &line("bypassPermissions"))), Some(Class::Bypass));
        assert_eq!(mode_in(&line("plan")), Some(Class::Prompting));
        assert_eq!(mode_in("{\"type\":\"user\"}\n"), None, "nothing said");
        // quoted inside a message, the field is escaped
        let quoted = "{\"type\":\"user\",\"text\":\"\\\"permissionMode\\\":\\\"bypassPermissions\\\"\"}\n";
        assert_eq!(mode_in(&(line("default") + quoted)), Some(Class::Prompting));
    }

    /// Status lines as claude draws them; a switch shows there at once.
    #[test]
    fn claude_class_from_the_status_line() {
        let screen = |status: &str| format!("● Done.\n\n{}\n❯ \n{}\n  {status}\n", "─".repeat(40), "─".repeat(40));
        assert_eq!(mode_shown(&screen("⏵⏵ bypass permissions on (shift+tab to cycle) · esc to interrupt · ← 2 agents")), Some(Class::Bypass));
        for other in ["⏵⏵ auto mode on (shift+tab to cycle)", "⏸ manual mode on · esc to interrupt", "⏵⏵ accept edits on (shift+tab to cycle)", "⏸ plan mode on (shift+tab to cycle)"] {
            assert_eq!(mode_shown(&screen(other)), Some(Class::Prompting), "{other}");
        }
        assert_eq!(mode_shown("● Done.\n❯ 1. Yes\n  2. No\n"), None, "no status line");
        // the words in the record above are not its status line
        let quoted = format!("  ⏵⏵ bypass permissions on (shift+tab to cycle)\n{}", "text\n".repeat(10));
        assert_eq!(mode_shown(&quoted), None);
    }

    #[test]
    fn claude_permission_prompt_is_not_a_question() {
        assert!(asks(" Bash command\n\n   make clean\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. No\n"));
        assert!(!asks(" ☐ Layout\n\n Do you want to split the file?\n\n ❯ 1. Split it\n   2. Keep one file\n"));
    }
}
