//! Whether a helper's still screen is its agent's own permission prompt,
//! told apart from any other stop that needs an answer (a question, a
//! menu, a dialog of the agent's).  Only a prompt in the agent's own
//! words counts: claude's "Do you want to …?" over a first choice of
//! "Yes", codex's "Would you like to …?", gemini's approval list.  kimi
//! draws none this build knows, so its stops are never told as one.

use marspot_peer::control::AgentKind;

use super::{CODEX_ASKS, choices_at_bottom, prompt_of};

/// Whether `screen`, the bottom of a helper's screen, is `agent`'s
/// permission prompt.
pub(in crate::plugins::helpers) fn asks(agent: AgentKind, screen: &str) -> bool {
    let screen = crate::pane_control::run_trailer::drop_status_lines(screen);
    match agent {
        AgentKind::Claude => choices_at_bottom(&screen) && claude_asks(&prompt_of(&screen)),
        AgentKind::Codex => choices_at_bottom(&screen) && prompt_of(&screen).trim_start().starts_with(CODEX_ASKS),
        AgentKind::Gemini => crate::plugins::gemini::screen::asks_approval(&screen),
        AgentKind::Kimi => false,
    }
}

fn claude_asks(prompt: &str) -> bool {
    let bare = |r: &str| r.trim_matches(|c: char| c.is_whitespace() || matches!(c, '│' | '❯' | '›' | '>')).to_string();
    let rows: Vec<String> = prompt.lines().map(bare).collect();
    rows.iter().any(|r| r.starts_with("Do you want to ") && r.ends_with('?')) && rows.iter().any(|r| r == "1. Yes")
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE: &str = "● Ran the tests\n\n────────────────────────────────────────\n Bash command\n\n   make clean\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. Yes, and don't ask again for make commands in /w\n   3. No, and tell Claude what to do differently (esc)\n\n Esc to cancel · Tab to amend\n";
    const CLAUDE_QUESTION: &str = "────────────────────────────────────────\n ☐ Layout\n\n Do you want to split the file?\n\n ❯ 1. Split it\n   2. Keep one file\n   3. Type something.\n\n Enter to select · Esc to cancel\n";
    const CODEX: &str = "  Would you like to run the following command?\n\n  $ make clean\n\n› 1. Yes, proceed (y)\n  2. No, and tell Codex what to do differently (esc)\n\n  Press enter to confirm or esc to cancel\n";
    const GEMINI: &str = "│ ? Shell cargo test │\n│ Allow execution of: 'cargo'? │\n│ ● 1. Allow once │\n│   2. Allow for this session │\n│   3. No, suggest changes (esc) │\n";
    const MENU: &str = "  Select a model\n\n› 1. gpt-6\n  2. gpt-6-mini\n";

    #[test]
    fn helpers_permission_prompt_is_the_agents_own() {
        assert!(asks(AgentKind::Claude, CLAUDE));
        assert!(!asks(AgentKind::Claude, CLAUDE_QUESTION), "a question claude asks is not a permission prompt");
        assert!(asks(AgentKind::Codex, CODEX));
        assert!(asks(AgentKind::Gemini, GEMINI));
        for agent in [AgentKind::Claude, AgentKind::Codex, AgentKind::Gemini, AgentKind::Kimi] {
            assert!(!asks(agent, MENU), "{agent:?}");
        }
        // another agent's prompt is not this one's
        assert!(!asks(AgentKind::Codex, CLAUDE) && !asks(AgentKind::Claude, CODEX));
        assert!(!asks(AgentKind::Kimi, CLAUDE), "kimi's is not known");
    }
}
