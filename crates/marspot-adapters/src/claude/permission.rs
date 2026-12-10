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
/// manual, accept edits, plan) the prompting one, and so is its input
/// box at the bottom with nothing under it but the default mode's
/// footer.  None when neither is among the last rows, as under a dialog,
/// or when something else took the status line's place: a suggestion
/// list, a notice, a frame drawn before its status line.
pub fn mode_shown(screen: &str) -> Option<Class> {
    const ROWS: usize = 8;
    let rows: Vec<&str> = screen.lines().rev().map(str::trim).filter(|r| !r.is_empty()).collect();
    let named = rows.iter().take(ROWS).find_map(|r| {
        let mode = r.strip_prefix("⏵⏵ ").or_else(|| r.strip_prefix("⏸ "))?;
        let named = mode.split(" · ").next()?.split(" (").next()?;
        named.ends_with(" on").then(|| if named == "bypass permissions on" { Class::Bypass } else { Class::Prompting })
    });
    named.or_else(|| input_box(&rows, ROWS).then_some(Class::Prompting))
}

/// Whether `rows`, a screen's non-empty rows from the bottom up, hold
/// claude's input box with its lower rule among the first `within`: a
/// row of `─`, the `❯` prompt row above it, and the upper rule above
/// that, with no row under the box but the default mode's footer.  A
/// choice in a dialog (`❯ 1. Yes`) is not the prompt.
fn input_box(rows: &[&str], within: usize) -> bool {
    const MIN_RULE: usize = 8;
    const DEFAULT_FOOTER: &str = "? for shortcuts";
    // a long typed prompt wraps over more rows than this
    const BOX_ROWS: usize = 24;
    let rule = |r: &str| r.chars().count() >= MIN_RULE && r.chars().all(|c| c == '─');
    let choice = |r: &str| {
        r.trim_start_matches('❯').trim_start().split_once(". ").is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    };
    let Some(bottom) = rows.iter().take(within).position(|r| rule(r)) else {
        return false;
    };
    if !rows[..bottom].iter().all(|r| r.starts_with(DEFAULT_FOOTER)) {
        return false;
    }
    let inside: Vec<&str> = rows[bottom + 1..].iter().take(BOX_ROWS).take_while(|r| !r.starts_with('─')).copied().collect();
    let closed = rows.get(bottom + 1 + inside.len()).is_some_and(|r| r.starts_with('─'));
    closed && inside.iter().any(|r| r.starts_with('❯') && !choice(r))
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
        assert_eq!(mode_shown(&screen("? for shortcuts")), Some(Class::Prompting), "default mode names none");
        let bare = format!("● Done.\n\n{}\n❯ \n{}\n", "─".repeat(40), "─".repeat(40));
        assert_eq!(mode_shown(&bare), Some(Class::Prompting), "nothing under the box");
        assert_eq!(mode_shown("● Done.\n❯ 1. Yes\n  2. No\n"), None, "no status line");
        let dialog = format!("{}\n Do you want to proceed?\n ❯ 1. Yes\n   2. No\n{}\n", "─".repeat(40), "─".repeat(40));
        assert_eq!(mode_shown(&dialog), None, "a dialog between rules is not the input box");
        // the words in the record above are not its status line
        let quoted = format!("  ⏵⏵ bypass permissions on (shift+tab to cycle)\n{}", "text\n".repeat(10));
        assert_eq!(mode_shown(&quoted), None);
    }

    /// What claude draws in the status line's place hides the mode:
    /// none is read off the box alone.
    #[test]
    fn claude_input_box_over_other_rows_shows_no_mode() {
        let rule = "─".repeat(40);
        let under = |rows: &str| format!("● Done.\n\n{rule}\n❯ /mo\n{rule}\n{rows}");
        let suggestions = "  /model                 Set the AI model for Claude Code\n  /mcp                   Manage MCP servers\n  /memory                Edit Claude memory files\n";
        assert_eq!(mode_shown(&under(suggestions)), None, "suggestion list");
        assert_eq!(mode_shown(&under("  Press Ctrl-C again to exit\n")), None, "notice");
        assert_eq!(mode_shown(&under("  ? for shortcuts\n")), Some(Class::Prompting));
        assert_eq!(mode_shown(&under("\n\n")), Some(Class::Prompting), "empty rows under the box");
    }

    #[test]
    fn claude_permission_prompt_is_not_a_question() {
        assert!(asks(" Bash command\n\n   make clean\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. No\n"));
        assert!(!asks(" ☐ Layout\n\n Do you want to split the file?\n\n ❯ 1. Split it\n   2. Keep one file\n"));
    }
}
