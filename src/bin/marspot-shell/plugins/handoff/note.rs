//! What the receiving agent is told became of the one it takes over from.

use super::switch::Leaving;
use super::transcript::Agent;
use super::{codex_stop, transcript};

/// What the receiving agent is told about the switch.  Stopping codex
/// happens here, before its TUI is taken down: the note has to say
/// what became of it.
pub(super) fn switch_note(leaving: &Leaving) -> transcript::Switch {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let (month, day, hour, minute) = marspot::cc_usage::local_mdhm(now);
    let at = format!("{month}/{day} {hour:02}:{minute:02}");
    let daemon = (leaving.agent == Agent::Codex).then(|| codex_stop::stop_thread(&leaving.home, leaving.session_id.as_deref()));
    let (left, stopped) = match daemon {
        // Other agents stop when their process exits.
        None => ("has exited".to_string(), true),
        Some(Ok(s)) => (left_codex(&s), true),
        Some(Err(e)) => (format!("has exited, but its background thread could not be reached ({e}) and may be carrying on"), false),
    };
    transcript::Switch { at, left, stopped }
}

fn left_codex(s: &codex_stop::Stopped) -> String {
    if !s.daemon_running {
        return "has exited; no codex daemon was running for its home, so nothing carries its thread on".to_string();
    }
    match (s.goal_paused, s.turn_interrupted) {
        (true, true) => "has exited, its goal was paused and the turn it was running was interrupted",
        (true, false) => "has exited and its goal was paused",
        (false, true) => "has exited and the turn it was running was interrupted",
        (false, false) => "has exited; it had no active goal and no turn running",
    }
    .to_string()
}

#[cfg(test)]
#[path = "note_tests.rs"]
mod tests;
