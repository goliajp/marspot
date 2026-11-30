//! What a Claude session is doing, read off the end of its record file:
//! finished its turn and waiting on its user, producing a turn, running
//! a tool, or parked on the approval of one.

use marspot_agent::state::Activity;

use super::text::top_level_str;

/// The record's own `type` — `assistant`, `user`, `system`,
/// `last-prompt`, `attachment`, `ai-title`, `mode`, `permission-mode`,
/// … (that list is what live records actually contain).
pub fn record_type(line: &str) -> Option<&str> {
    top_level_str(line, "type")
}

/// Classify one conversation record.  Split from the file read so the
/// shape rules are testable against literal records.
///
/// `has_young_child` answers "does claude have a process younger than
/// this record" (see [`young_child`]): a tool that shells out shows up
/// as a child of claude while an approval prompt shows nothing.
pub fn activity_from_last_record(line: &str, has_young_child: bool) -> Activity {
    match record_type(line) {
        Some("assistant") => {
            if line.contains("\"type\":\"tool_use\"") {
                Activity::ToolPending { executing: has_young_child }
            } else {
                Activity::AwaitingUser
            }
        }
        // a user record is either a real prompt or the record of a tool
        // result; both leave the assistant owing the next record
        Some("user") => Activity::Working,
        _ => Activity::Unknown,
    }
}

/// True for records that say nothing about whose turn it is and must be
/// skipped when scanning back for the conversation's last state.
///
/// Claude writes `{"type":"system","subtype":"turn_duration",…}` after
/// the assistant's closing message, so the most common resting state, a
/// finished turn waiting on the user, sits behind one of these.
pub fn is_bookkeeping_record(line: &str) -> bool {
    !matches!(record_type(line), Some("assistant") | Some("user"))
}

/// Classify a session by the last conversation record in its tail
/// window; `Unknown` when there is no window or no such record in it.
pub fn activity_of(tail: Option<&str>, has_young_child: bool) -> Activity {
    let Some(s) = tail else {
        return Activity::Unknown;
    };
    // bounded so a long run of bookkeeping records can't turn one look
    // into a scan of the whole window
    const MAX_SKIP: usize = 64;
    match s.lines().rev().filter(|l| !l.trim().is_empty()).take(MAX_SKIP).find(|l| !is_bookkeeping_record(l)) {
        Some(last) => activity_from_last_record(last, has_young_child),
        None => Activity::Unknown,
    }
}

/// Whether claude has a process younger than the last write to its
/// record (`written`, unix seconds), given the start times of all of
/// claude's descendants: a tool that shells out is one, while
/// long-lived children (MCP servers, started with the session) are
/// older.
pub fn young_child(written: u64, descendant_starts: impl IntoIterator<Item = u64>) -> bool {
    descendant_starts.into_iter().any(|start| start >= written)
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOOL_USE: &str = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"tool_use","id":"toolu_1","name":"Bash","input":{}}]}}"#;
    const TEXT: &str = r#"{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"done"}]}}"#;
    const TURN_OVER: &str = r#"{"type":"system","subtype":"turn_duration","durationMs":5733}"#;

    /// Waiting on an approval is a tool use with nothing running under
    /// claude; the same record with a younger child is the tool running.
    #[test]
    fn claude_activity_tells_approval_from_a_running_tool() {
        assert_eq!(activity_of(Some(TOOL_USE), false), Activity::ToolPending { executing: false });
        assert_eq!(activity_of(Some(TOOL_USE), true), Activity::ToolPending { executing: true });
        assert_eq!(activity_of(Some(&format!("{TEXT}\n{TURN_OVER}\n")), false), Activity::AwaitingUser);
        assert_eq!(activity_of(None, false), Activity::Unknown);
    }

    #[test]
    fn claude_young_child_is_one_started_at_or_after_the_write() {
        assert!(!young_child(5_000, []));
        assert!(!young_child(5_000, [4_999]));
        assert!(young_child(5_000, [4_000, 5_000]));
    }
}
