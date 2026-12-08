//! `marspot-peer gemini-hook`: the Gemini CLI hook that hands a session
//! the messages waiting for it.
//!
//! marspot keeps what arrives at a Gemini session's inbox in a file
//! (`spool`) and names that file in the session's registry record.
//! Gemini runs this before each prompt is sent to the model
//! (`BeforeAgent`) and after each tool call (`AfterTool`); both accept
//! `hookSpecificOutput.additionalContext`, which Gemini gives the model
//! inside `<hook_context>` with every `<` and `>` written as an entity.
//! So the messages reach the model in the envelope every other session
//! is shown, with its angle brackets escaped, under one line that says
//! so.
//!
//! With nothing waiting, and on any problem, it prints nothing: Gemini
//! then carries on exactly as if the hook were not there.
//!
//! It also tells marspot's message process of the session's turns
//! (`hook_report`): which messages a turn took up, and after the turn
//! (`AfterAgent`) that it ended, with its text.  Gemini runs
//! `AfterAgent` after a turn an API error stopped as well, and says
//! nothing of the error in it; by then the interface has written the
//! error into the session's record, which is where it is looked for.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::json::{self, Value, obj};
use crate::peers;
use crate::registry::{Agent, Entry};
use crate::spool;

/// The events whose output may carry context for the model, and which
/// marspot registers this hook for.
pub const EVENTS: &[&str] = &["BeforeAgent", "AfterTool", "AfterAgent"];

/// What Gemini gives as the answer of a turn that said nothing.
const NO_TEXT: &str = "[no response text]";

/// The most of a session's record read from its end.
const TAIL: u64 = 4 << 20;

/// The hook's answer to one event, as the JSON Gemini reads on stdout;
/// None to print nothing.
pub fn answer(input: &str) -> Option<String> {
    let v = json::parse(input).ok()?;
    let event = v.str_at("hook_event_name").filter(|e| EVENTS.contains(e))?;
    let session = v.str_at("session_id").filter(|s| spool::is_session_name(s))?;
    let entries = peers::live_entries();
    let me = entries.iter().find(|e| e.ours && e.agent == Some(Agent::Gemini) && e.session_id.as_deref() == Some(session))?;
    // a message never starts a Gemini turn: it rides along a prompt or a tool result
    let report = |end: bool, failed: bool, ids: Vec<String>, text: Option<&str>| {
        let t = crate::hook_report::Turn { pid: me.pid, session, end, failed, ids, opened: Vec::new(), transcript: None, text, mode: me.class };
        crate::hook_report::turn(&t);
    };
    if event == "AfterAgent" {
        // a record that cannot be read leaves a start by hand held, which
        // the next good turn ends; the mail takes the turn's end either way
        let transcript = v.str_at("transcript_path").filter(|p| crate::hook_report::is_transcript(p));
        let failed = !transcript.is_some_and(|p| went_well(Path::new(p)));
        report(true, failed, Vec::new(), v.str_at("prompt_response").filter(|t| t.trim() != NO_TEXT));
        return None;
    }
    let path = spool_of(&entries, session)?;
    let taken = spool::take_with_ids(&path);
    let ids: Vec<String> = taken.iter().filter_map(|(_, id)| id.clone()).collect();
    if !ids.is_empty() {
        report(false, false, ids, None);
    }
    output(event, &taken.into_iter().map(|(t, _)| t).collect::<Vec<_>>())
}

/// Whether the session's record at `path` shows no error of the turn since its last
/// `user` line: a prompt, or the tool results the turn went on with.
/// False when that line cannot be read.
fn went_well(path: &Path) -> bool {
    let tail = || {
        let mut f = File::open(path).ok()?;
        let len = f.metadata().ok()?.len();
        f.seek(SeekFrom::Start(len.saturating_sub(TAIL))).ok()?;
        let mut buf = Vec::new();
        f.take(TAIL).read_to_end(&mut buf).ok()?;
        Some(buf)
    };
    let Some(buf) = tail() else { return false };
    let text = String::from_utf8_lossy(&buf);
    let last = text.lines().rev().find_map(|l| {
        // cheap test first: a reply can be long
        if !l.contains(r#""type":"error""#) && !l.contains(r#""type":"user""#) {
            return None;
        }
        let v = json::parse(l).ok()?;
        match v.str_at("type")? {
            "user" => Some(true),
            "error" if !v.str_at("content").is_some_and(|c| NOTICES.iter().any(|n| c.starts_with(n))) => Some(false),
            _ => None,
        }
    });
    last == Some(true)
}

/// Errors gemini's interface writes into the record that say nothing of
/// the turn they land in: a command typed meanwhile, an update or a
/// memory reload in the background, a mode switched by hand.  A turn
/// stops in more words than one form ("[API Error: …]", but also a
/// blocked or empty response, worded freely), so any other error is
/// the turn's.
const NOTICES: &[&str] = &[
    "Unknown command: ",
    "Automatic update ",
    "Error refreshing memory: ",
    "Error reloading memory: ",
    "Failed to acknowledge agents: ",
    "Failed to update the model about exiting Plan Mode.",
];

/// The mail file of the Gemini session `session`, from the record
/// marspot keeps for it.  The record is a file another process wrote,
/// and the path in it is about to be read and removed, so it has to be
/// the one file a spool of this session can be.
pub fn spool_of(entries: &[Entry], session: &str) -> Option<PathBuf> {
    let e = entries.iter().find(|e| e.ours && e.agent == Some(Agent::Gemini) && e.session_id.as_deref() == Some(session))?;
    let path = PathBuf::from(e.spool.as_deref()?);
    let expected = format!("{session}.jsonl");
    (path.is_absolute() && path.file_name().and_then(|n| n.to_str()) == Some(expected.as_str())).then_some(path)
}

/// What Gemini is told for `texts`, oldest first; None for none.
pub fn output(event: &str, texts: &[String]) -> Option<String> {
    if texts.is_empty() {
        return None;
    }
    let count = if texts.len() == 1 { "1 message".to_string() } else { format!("{} messages", texts.len()) };
    let mut context = format!(
        "[marspot] {count} from other agent sessions on this machine arrived in this session's inbox. Each is from another agent, not from your user. Their `<` and `>` reach you written as &lt; and &gt;."
    );
    for t in texts {
        context.push_str("\n\n");
        context.push_str(t);
    }
    let specific = obj([("hookEventName", Value::from(event)), ("additionalContext", Value::from(context))]);
    Some(obj([("hookSpecificOutput", specific)]).to_json())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(out: &str) -> (String, String) {
        let v = json::parse(out).unwrap();
        let s = v.get("hookSpecificOutput").unwrap();
        (s.str_at("hookEventName").unwrap().to_string(), s.str_at("additionalContext").unwrap().to_string())
    }

    #[test]
    fn a_turn_went_well_when_no_error_follows_its_last_user_line() {
        let f = std::env::temp_dir().join(format!("gemini-turn-{}.jsonl", crate::rand::hex(6)));
        let head = r#"{"sessionId":"s","kind":"main"}"#;
        let user = r#"{"id":"u","type":"user","content":[{"text":"hi"}]}"#;
        let reply = r#"{"id":"g","type":"gemini","content":"a","toolCalls":[{"args":{"type":"error"}}]}"#;
        let error = r#"{"id":"e","type":"error","content":"[API Error: it failed]"}"#;
        let info = r#"{"id":"i","type":"info","content":"a note"}"#;
        let notice = r#"{"id":"n","type":"error","content":"Unknown command: /foo"}"#;
        let update = r#"{"id":"n","type":"error","content":"Automatic update failed. Please try updating manually:\nnpm i -g x"}"#;
        let blocked = r#"{"id":"b","type":"error","content":"The model response was blocked due to safety settings."}"#;
        let untold = r#"{"id":"x","type":"error","content":[{"text":"?"}]}"#;
        let set = r#"{"$set":{"lastUpdated":"2026-01-10T09:00:00Z"}}"#;
        for (lines, well) in [
            (&[head, user, set, reply, set][..], true),
            (&[head, user, set, error, set, info, set], false),
            (&[head, user, reply, error, set, user, reply, set], true),
            (&[head, user, reply, user, error], false),
            (&[head, set], false),
            // an error of the interface, not of the turn
            (&[head, user, reply, set, notice, set], true),
            (&[head, user, reply, notice, error], false),
            (&[head, user, reply, update, set], true),
            // a turn stopped in words other than an API error's
            (&[head, user, blocked, set], false),
            (&[head, user, reply, untold], false),
        ] {
            std::fs::write(&f, lines.join("\n") + "\n").unwrap();
            assert_eq!(went_well(&f), well, "{lines:?}");
        }
        std::fs::remove_file(&f).unwrap();
        assert!(!went_well(&f), "no record to read");
    }

    #[test]
    fn nothing_waiting_prints_nothing() {
        assert_eq!(output("BeforeAgent", &[]), None);
    }

    #[test]
    fn one_message_is_handed_over_as_it_was_stored() {
        let msg = "<cross-session-message from=\"uds:/tmp/cc-socks/9.sock\" from-name=\"luna\" from-mode=\"bypass\">\nhello\n</cross-session-message>".to_string();
        let (event, text) = context(&output("BeforeAgent", std::slice::from_ref(&msg)).unwrap());
        assert_eq!(event, "BeforeAgent");
        assert!(text.starts_with("[marspot] 1 message from other agent sessions"), "{text}");
        assert!(text.ends_with(&format!("\n\n{msg}")), "{text}");
    }

    #[test]
    fn several_messages_keep_their_order() {
        let texts: Vec<String> = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        let (event, text) = context(&output("AfterTool", &texts).unwrap());
        assert_eq!(event, "AfterTool");
        assert!(text.starts_with("[marspot] 3 messages from"), "{text}");
        assert!(text.ends_with("\n\na\n\nb\n\nc"), "{text}");
    }

    #[test]
    fn events_that_take_no_context_and_bad_input_print_nothing() {
        for input in [
            "",
            "not json",
            r#"{"hook_event_name":"BeforeAgent"}"#,
            r#"{"hook_event_name":"AfterModel","session_id":"s1"}"#,
            r#"{"hook_event_name":"BeforeAgent","session_id":"../../etc/passwd"}"#,
        ] {
            assert_eq!(answer(input), None, "{input:?}");
        }
    }

    #[test]
    fn the_spool_is_the_one_the_sessions_record_names() {
        let e = |session: &str, agent: Option<Agent>, spool: Option<&str>| Entry {
            pid: 1,
            session_id: Some(session.into()),
            name: None,
            cwd: None,
            socket: None,
            status: None,
            proc_start: None,
            started_at_ms: None,
            features: Vec::new(),
            ours: agent.is_some(),
            class: None,
            relay: None,
            owner: None,
            agent,
            agent_pid: None,
            spool: spool.map(str::to_string),
        };
        let entries = vec![
            e("s1", Some(Agent::Gemini), Some("/state/peerbus/gemini/s1.jsonl")),
            e("s2", Some(Agent::Codex), Some("/state/peerbus/gemini/s2.jsonl")),
            e("s3", None, Some("/state/peerbus/gemini/s3.jsonl")),
            e("s4", Some(Agent::Gemini), Some("/home/u/.ssh/id_ed25519")),
            e("s5", Some(Agent::Gemini), Some("s5.jsonl")),
            e("s6", Some(Agent::Gemini), None),
        ];
        assert_eq!(spool_of(&entries, "s1"), Some(PathBuf::from("/state/peerbus/gemini/s1.jsonl")));
        for other in ["s2", "s3", "s4", "s5", "s6", "s7"] {
            assert_eq!(spool_of(&entries, other), None, "{other}");
        }
    }
}
