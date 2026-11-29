//! What a switch reads of a command line, and the words it says a held
//! move with.

use marspot::ui::strings::Msg;

use super::pane::is_thread_id;
use super::update;
use crate::plugins::peerbus::moving::Held;

/// `codex` or `codex resume <id>`, either with `-m <model>`: a command
/// line the resume line can stand in for.
pub(super) fn movable_argv(argv: &[String]) -> bool {
    let resumes = argv.get(1).is_some_and(|a| a == "resume");
    update::plain_argv(argv) && (!resumes || argv.get(2).is_some_and(|id| is_thread_id(id)))
}

/// The hint beside the badge for a move peerbus held.
pub(super) fn hint_of(h: Held) -> Msg {
    match h {
        Held::Busy => Msg::BadgeCodexTurnRunning,
        Held::ChildRunning => Msg::BadgeCodexAgentRunning,
        Held::Queued => Msg::BadgeCodexQueued,
        Held::Moving => Msg::BadgeCodexSwitching,
        Held::NotBound => Msg::BadgeCodexNotTracked,
        Held::Unknown => Msg::BadgeCodexStateUnknown,
    }
}

/// Why peerbus held a move, as the credits rule and the allocation log it.
pub(super) fn held_word(h: Held) -> &'static str {
    match h {
        Held::Busy => "busy",
        Held::ChildRunning => "sub_agent",
        Held::Queued => "queued",
        Held::Moving => "switching",
        Held::NotBound => "not_bound",
        Held::Unknown => "state_unknown",
    }
}
