//! Codex's permission prompt, as its screen shows it.

/// How codex's approval prompt opens: "Would you like to run the
/// following command?", "Would you like to make the following edits?".
pub const ASKS: &str = "Would you like to ";

/// Whether `prompt`, the prompt at the bottom of a screen whose choices
/// wait for an answer, is codex's own permission prompt.
pub fn asks(prompt: &str) -> bool {
    prompt.trim_start().starts_with(ASKS)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codex_permission_prompt_opens_with_its_question() {
        assert!(asks("  Would you like to run the following command?\n\n  $ make clean\n\n› 1. Yes, proceed (y)\n"));
        assert!(!asks("  Select a model\n\n› 1. gpt-6\n"));
    }
}
