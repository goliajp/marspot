//! When the session last finished a turn a person started.
//!
//! The CLI marks a prompt with where it came from (`origin.kind`): a
//! person's own (`human`: typed, queued while a turn ran, or a
//! suggestion taken), another session's message (`peer`), a background
//! task's notice, a continuation of its own.  The end of each turn of
//! the main conversation is a `turn_duration` record.
//!
//! A turn that failed or was interrupted writes that record too, and is
//! not one the person finished: it ends on an assistant line flagged
//! `isApiErrorMessage`, or on a user line saying it was interrupted.
//! An error the CLI retries is a `system` line, so a turn that got past
//! one counts as finished.
//!
//! A turn with tool calls can write far more than one tail window
//! between its prompt and its end, so the prompt is kept across reads.

use marspot_json::Value;

use super::text::{top_level_str, unix_of_iso};

const HUMAN: &str = r#""origin":{"kind":"human""#;
const API_ERROR: &str = r#""isApiErrorMessage":true"#;
const INTERRUPTED: &str = "[Request interrupted by user";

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
                Some(of @ ("user" | "assistant")) if open.is_some() && broke_off(line, of) => {
                    let Some(t) = at() else { continue };
                    open = open.filter(|p| *p > t);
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

/// Whether the main conversation's line of type `of` says its turn
/// failed or was interrupted.  Parsed once it may: a tool's result or
/// input can quote either.
fn broke_off(line: &str, of: &str) -> bool {
    if !line.contains(if of == "user" { INTERRUPTED } else { API_ERROR }) {
        return false;
    }
    let Ok(v) = marspot_json::parse(line) else { return false };
    if of == "assistant" {
        return v.get("isApiErrorMessage").and_then(Value::bool) == Some(true);
    }
    let Some(content) = v.at(&["message", "content"]) else { return false };
    let texts = content.arr().iter().filter(|c| c.str_at("type") == Some("text")).filter_map(|c| c.str_at("text"));
    content.str().into_iter().chain(texts).any(|t| t.starts_with(INTERRUPTED))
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

    fn api_error(at: &str, error: &str) -> String {
        format!(r#"{{"parentUuid":"p","isSidechain":false,"type":"assistant","timestamp":"{at}","message":{{"model":"<synthetic>","role":"assistant","content":[{{"type":"text","text":"it failed"}}]}},"error":"{error}","isApiErrorMessage":true}}"#)
    }

    fn user(content: &str, at: &str) -> String {
        format!(r#"{{"parentUuid":"p","isSidechain":false,"type":"user","message":{{"role":"user","content":{content}}},"timestamp":"{at}"}}"#)
    }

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

    #[test]
    fn a_turn_that_failed_is_not_one_the_person_finished() {
        let failed = [prompt("human", "2026-01-10T09:00:00Z"), api_error("2026-01-10T09:00:02Z", "authentication_failed"), turn_end("2026-01-10T09:00:02Z")].join("\n");
        assert_eq!(last_done(&failed), None);
        let good = [prompt("human", "2026-01-10T09:05:00Z"), turn_end("2026-01-10T09:05:09Z")].join("\n");
        assert_eq!(last_done(&format!("{failed}\n{good}")), Some(at("2026-01-10T09:05:09Z")), "the next turn went well");

        // a turn that goes on past a quoted error is finished as any other
        let quoted = r#"{"parentUuid":"p","isSidechain":false,"type":"assistant","timestamp":"2026-01-10T09:00:02Z","message":{"role":"assistant","content":[{"type":"tool_use","name":"Write","input":{"isApiErrorMessage":true}}]}}"#;
        let went_on = [prompt("human", "2026-01-10T09:00:00Z"), quoted.into(), TOOL.into(), turn_end("2026-01-10T09:00:05Z")].join("\n");
        assert_eq!(last_done(&went_on), Some(at("2026-01-10T09:00:05Z")));
    }

    #[test]
    fn an_interrupted_turn_is_not_one_the_person_finished() {
        let good = [prompt("human", "2026-01-10T09:05:00Z"), turn_end("2026-01-10T09:05:09Z")].join("\n");
        for said in [r#""[Request interrupted by user]""#, r#"[{"type":"text","text":"[Request interrupted by user for tool use]"}]"#] {
            // the turn after it was started by no prompt of anybody's
            let tail = [prompt("human", "2026-01-10T09:00:00Z"), user(said, "2026-01-10T09:00:02Z"), user(r#""go on""#, "2026-01-10T09:01:00Z"), turn_end("2026-01-10T09:01:05Z")].join("\n");
            assert_eq!(last_done(&tail), None, "{said}");
            assert_eq!(last_done(&format!("{tail}\n{good}")), Some(at("2026-01-10T09:05:09Z")), "{said}");
        }
        // a tool's result that quotes one, and a person's prompt that does
        let result = user(r#"[{"type":"tool_result","content":"[Request interrupted by user]"}]"#, "2026-01-10T09:05:04Z");
        assert_eq!(last_done(&good.replace('\n', &format!("\n{result}\n"))), Some(at("2026-01-10T09:05:09Z")));
        assert_eq!(last_done(&good.replace("go on", INTERRUPTED)), Some(at("2026-01-10T09:05:09Z")));
    }

    /// The failed turn read in two windows, the second without its
    /// prompt, then one that holds both turns.
    #[test]
    fn a_turn_that_failed_is_not_finished_by_a_later_window() {
        let since = at("2026-01-10T08:59:00Z");
        let mut turns = PersonTurns::default();
        assert_eq!(turns.read(&prompt("human", "2026-01-10T09:00:00Z"), since), None);
        let end = [api_error("2026-01-10T09:20:00Z", "server_error"), turn_end("2026-01-10T09:20:00Z")].join("\n");
        assert_eq!(turns.read(&end, since), None);
        assert_eq!(turns.read(&end, since), None, "read again, the same");
        // the next prompt, read while the failed turn is still in the window
        let next = format!("{end}\n{}", prompt("human", "2026-01-10T09:30:00Z"));
        assert_eq!(turns.read(&next, since), None);
        assert_eq!(turns.read(&next, since), None);
        assert_eq!(turns.read(&format!("{end}\n{}", turn_end("2026-01-10T09:30:07Z")), since), Some(at("2026-01-10T09:30:07Z")), "an older error is not the open turn's");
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
