//! What a switch's end asks for, by the step it ended at, what claude
//! is told when it comes back, and what it goes back to.

use std::path::PathBuf;

use super::super::*;

/// What a switch's end leaves to do.
#[derive(Debug, PartialEq, Eq)]
pub(in crate::plugins::claudecode) enum After {
    /// claude was never taken down, or is back.
    Nothing,
    /// Start it again on this account.
    Relaunch { profile: u8, why: &'static str },
}

/// What to do after a switch from `from` to `to` ended with `outcome`,
/// by the step it ended at; whether claude is in the pane is read when
/// the relaunch would start.
pub(in crate::plugins::claudecode) fn after_switch(outcome: &pty_op::OpOutcome, terminate_at: usize, resume_at: usize, from: u8, to: u8) -> After {
    use pty_op::OpOutcome as O;
    match outcome {
        O::Done | O::DrawnLate { .. } => After::Nothing,
        O::TimedOut { step, .. } | O::Failed { step, .. } if *step < terminate_at => After::Nothing,
        O::TimedOut { step, .. } | O::Failed { step, .. } if *step <= resume_at => {
            After::Relaunch { profile: to, why: "the switch stopped before its line was typed" }
        }
        O::TimedOut { .. } | O::Failed { .. } => {
            After::Relaunch { profile: from, why: "the switch's line was typed and claude did not come up" }
        }
        O::Cancelled(_) => After::Relaunch { profile: from, why: "the switch was cancelled" },
    }
}

/// What claude is told when it comes back on `profile`.
pub(in crate::plugins::claudecode) fn relaunch_word(profile: u8, to: u8, switch_word: Option<&str>) -> Option<String> {
    if profile == to {
        return switch_word.map(str::to_string);
    }
    Some(crate::plugins::handoff::after_failed_switch(&format!("P{to}")))
}

/// The `CLAUDE_CONFIG_DIR` the source claude ran with: its own
/// directory, or none for the default account.  Unknown (the
/// environment was not read): no source to go back to.
pub(in crate::plugins::claudecode) fn source_config(meta: &BindMeta) -> Option<Option<PathBuf>> {
    match (&meta.config_dir, meta.profile_num) {
        (Some(dir), _) => Some(Some(PathBuf::from(dir))),
        (None, PROFILE_DEFAULT) => Some(None),
        (None, _) => None,
    }
}

/// Account `n` as the person reads it: `P?` when it has no number.
pub(in crate::plugins::claudecode) fn named(n: u8) -> String {
    if n == PROFILE_UNKNOWN { "P?".to_string() } else { format!("P{n}") }
}
