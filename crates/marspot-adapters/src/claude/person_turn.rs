//! When the session last finished a turn a person started.
//!
//! The CLI marks a prompt with where it came from (`origin.kind`): a
//! person's own (`human`: typed, queued while a turn ran, or a
//! suggestion taken), another session's message (`peer`), a background
//! task's notice, a continuation of its own.  The end of each turn of
//! the main conversation is a `turn_duration` record.

use super::text::{top_level_str, unix_of_iso};

const HUMAN: &str = r#""origin":{"kind":"human""#;

/// The time of the newest turn end in `tail` whose turn a person's
/// prompt started; None when the tail has none.
pub fn last_done(tail: &str) -> Option<i64> {
    let (mut human, mut done) = (false, None);
    for line in tail.lines() {
        if line.contains(r#""isSidechain":true"#) {
            continue;
        }
        match top_level_str(line, "type") {
            Some("user") if line.contains(r#""origin":{"kind":"#) => human = line.contains(HUMAN),
            Some("system") if top_level_str(line, "subtype") == Some("turn_duration") => {
                let ended = std::mem::take(&mut human).then(|| top_level_str(line, "timestamp").and_then(unix_of_iso));
                done = ended.flatten().or(done);
            }
            _ => {}
        }
    }
    done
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

    #[test]
    fn a_turn_a_person_started_ends_at_its_turn_duration() {
        let at = |s: &str| unix_of_iso(s);
        let tail = [prompt("human", "2026-01-10T09:00:00Z"), TOOL.into(), turn_end("2026-01-10T09:00:05Z")].join("\n");
        assert_eq!(last_done(&tail), at("2026-01-10T09:00:05Z"));

        // a peer's message and a task's notice start turns no person started
        let others = [prompt("peer", "2026-01-10T09:01:00Z"), turn_end("2026-01-10T09:01:05Z"), prompt("task-notification", "2026-01-10T09:02:00Z"), turn_end("2026-01-10T09:02:05Z")].join("\n");
        assert_eq!(last_done(&others), None);
        assert_eq!(last_done(&format!("{tail}\n{others}")), at("2026-01-10T09:00:05Z"), "the person's stays the newest");

        // a turn still running has not ended
        assert_eq!(last_done(&prompt("human", "2026-01-10T09:03:00Z")), None);
        let side = turn_end("2026-01-10T09:04:00Z").replace(r#""isSidechain":false"#, r#""isSidechain":true"#);
        assert_eq!(last_done(&format!("{}\n{side}", prompt("human", "2026-01-10T09:03:00Z"))), None, "an agent's turn inside the session");
    }
}
