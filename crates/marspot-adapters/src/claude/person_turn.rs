//! When the session last finished a turn a person started.
//!
//! The CLI marks a prompt with where it came from (`origin.kind`): a
//! person's own (`human`: typed, queued while a turn ran, or a
//! suggestion taken), another session's message (`peer`), a background
//! task's notice, a continuation of its own.  The end of each turn of
//! the main conversation is a `turn_duration` record.
//!
//! A turn with tool calls can write far more than one tail window
//! between its prompt and its end, so the prompt is kept across reads.

use super::text::{top_level_str, unix_of_iso};

const HUMAN: &str = r#""origin":{"kind":"human""#;

/// What one transcript has shown of a person's turns since a launch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PersonTurns {
    /// The newest person's prompt whose turn has not been seen to end.
    open: Option<i64>,
    /// The newest end of a turn a person started.
    done: Option<i64>,
}

impl PersonTurns {
    /// Reads the tail window `tail` of the transcript of a claude
    /// launched at `since` (unix seconds), as this is read again on every
    /// file version; the newest turn end whose turn a person's prompt at
    /// or after `since` started.  Reading the same window twice changes
    /// nothing.
    pub fn read(&mut self, tail: &str, since: i64) -> Option<i64> {
        let mut open = self.open.filter(|p| *p >= since);
        for line in tail.lines() {
            if line.contains(r#""isSidechain":true"#) {
                continue;
            }
            let at = || top_level_str(line, "timestamp").and_then(unix_of_iso);
            match top_level_str(line, "type") {
                Some("user") if line.contains(r#""origin":{"kind":"#) => {
                    let Some(t) = at() else { continue };
                    if line.contains(HUMAN) {
                        open = (t >= since).then_some(t).or(open.filter(|p| *p > t));
                    } else if open.is_some_and(|p| t >= p) {
                        open = None;
                    }
                }
                Some("system") if top_level_str(line, "subtype") == Some("turn_duration") => {
                    let Some(t) = at() else { continue };
                    if open.is_some_and(|p| t >= p) {
                        open = None;
                        self.done = self.done.max(Some(t));
                    }
                }
                _ => {}
            }
        }
        self.open = open;
        self.done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(kind: &str, at: &str) -> String {
        format!(r#"{{"parentUuid":"p","isSidechain":false,"type":"user","message":{{"role":"user","content":"go on"}},"timestamp":"{at}","origin":{{"kind":"{kind}"}}}}"#)
    }

    fn turn_end(at: &str) -> String {
        format!(r#"{{"parentUuid":"p","isSidechain":false,"type":"system","subtype":"turn_duration","durationMs":900,"timestamp":"{at}"}}"#)
    }

    const TOOL: &str = r#"{"parentUuid":"p","isSidechain":false,"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"ok"}]},"timestamp":"2026-01-10T09:00:03Z"}"#;

    fn at(s: &str) -> i64 {
        unix_of_iso(s).unwrap()
    }

    fn last_done(tail: &str) -> Option<i64> {
        PersonTurns::default().read(tail, 0)
    }

    #[test]
    fn a_turn_a_person_started_ends_at_its_turn_duration() {
        let tail = [prompt("human", "2026-01-10T09:00:00Z"), TOOL.into(), turn_end("2026-01-10T09:00:05Z")].join("\n");
        assert_eq!(last_done(&tail), Some(at("2026-01-10T09:00:05Z")));

        // a peer's message and a task's notice start turns no person started
        let others = [prompt("peer", "2026-01-10T09:01:00Z"), turn_end("2026-01-10T09:01:05Z"), prompt("task-notification", "2026-01-10T09:02:00Z"), turn_end("2026-01-10T09:02:05Z")].join("\n");
        assert_eq!(last_done(&others), None);
        assert_eq!(last_done(&format!("{tail}\n{others}")), Some(at("2026-01-10T09:00:05Z")), "the person's stays the newest");

        // a turn still running has not ended
        assert_eq!(last_done(&prompt("human", "2026-01-10T09:03:00Z")), None);
        let side = turn_end("2026-01-10T09:04:00Z").replace(r#""isSidechain":false"#, r#""isSidechain":true"#);
        assert_eq!(last_done(&format!("{}\n{side}", prompt("human", "2026-01-10T09:03:00Z"))), None, "an agent's turn inside the session");
    }

    /// The prompt in one window, its end in a later one that no longer
    /// holds it.
    #[test]
    fn a_prompt_read_earlier_is_ended_by_a_turn_end_read_later() {
        let mut turns = PersonTurns::default();
        let since = at("2026-01-10T08:59:00Z");
        assert_eq!(turns.read(&[prompt("human", "2026-01-10T09:00:00Z"), TOOL.into()].join("\n"), since), None);
        assert_eq!(turns.read(TOOL, since), None, "the same turn, still running");
        let end = [TOOL.to_string(), turn_end("2026-01-10T09:20:00Z")].join("\n");
        assert_eq!(turns.read(&end, since), Some(at("2026-01-10T09:20:00Z")));
        assert_eq!(turns.read(&end, since), Some(at("2026-01-10T09:20:00Z")), "read again, the same");

        // a prompt from before the launch is the conversation it resumed
        let mut resumed = PersonTurns::default();
        let late = at("2026-01-10T09:10:00Z");
        assert_eq!(resumed.read(&prompt("human", "2026-01-10T09:00:00Z"), late), None);
        assert_eq!(resumed.read(&end, late), None);

        // a peer's message after the person's prompt starts a turn of its own
        let mut peer = PersonTurns::default();
        peer.read(&prompt("human", "2026-01-10T09:00:00Z"), since);
        peer.read(&prompt("peer", "2026-01-10T09:05:00Z"), since);
        assert_eq!(peer.read(&end, since), None);
    }
}
