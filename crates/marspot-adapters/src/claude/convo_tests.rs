use super::*;
use marspot_agent::types::convo::{LINE_BYTES, line_of};

const FIXTURE: &str = include_str!("fixtures/convo_session.jsonl");

/// Every marker the fixture plants where a remote client must not see it.
const HIDDEN: [&str; 16] = [
    "QUEUE_MARK",
    "GREP_MARK",
    "AGENT_MARK",
    "AGENT_PROMPT_MARK",
    "FETCH_MARK",
    "FETCH_PROMPT_MARK",
    "SYSPROMPT_MARK",
    "REMINDER_MARK",
    "THINK_MARK",
    "FILE_MARK",
    "EDIT_OLD_MARK",
    "EDIT_NEW_MARK",
    "WRITE_MARK",
    "SIDECHAIN_MARK",
    "HOOK_MARK",
    "SUMMARY_MARK",
];

/// Messages as a client holds them: status changes applied in place.
#[derive(Default)]
struct Held(Vec<ConvoMsg>);

impl ConvoSink for Held {
    fn message(&mut self, m: ConvoMsg) {
        self.0.push(m);
    }
    fn status(&mut self, seq: u64, s: CallStatus) {
        let m = self
            .0
            .iter_mut()
            .find(|m| m.seq == seq)
            .expect("a status for a message never sent");
        m.status = Some(s);
    }
}

fn fold_in(chunks: &[&[u8]], st: &mut ConvoFold) -> Vec<ConvoMsg> {
    let mut held = Held::default();
    let mut pending: Vec<u8> = Vec::new();
    for c in chunks {
        pending.extend_from_slice(c);
        let before = st.at;
        convo_fold(&pending, st, &ConvoCaps::DEFAULT, &mut held);
        pending.drain(..(st.at - before) as usize);
    }
    held.0
}

fn whole() -> Vec<ConvoMsg> {
    fold_in(&[FIXTURE.as_bytes()], &mut ConvoFold::from_start())
}

use ConvoRole::*;

#[test]
fn convo_claude_fixture_folds_into_what_the_terminal_shows() {
    let msgs = whole();
    let got: Vec<_> = msgs
        .iter()
        .map(|m| (m.role, m.tool.as_str(), m.text.as_str(), m.status))
        .collect();
    let done = Some(CallStatus::Done);
    let edit_line = "The file /work/demo/src/lib.rs has been updated. Here's the result of running `cat -n` on a snippet:";
    let refusal = "The user doesn't want to proceed with this tool use. The tool use was rejected (eg. if it was a file edit, the new_string was NOT written to the file). STOP what you are doing and wait for the user to tell you how to proceed.";
    let want = vec![
        (User, "", "Please fix the parser", None),
        (Notice, "", THINKING, None),
        (Assistant, "", "Looking at it.", None),
        (ToolCall, "Read", "/work/demo/src/lib.rs", done),
        (ToolResult, "Read", "Read 2 lines", done),
        (ToolCall, "Edit", "/work/demo/src/lib.rs", done),
        (ToolResult, "Edit", edit_line, done),
        (
            ToolCall,
            "Write",
            "/work/demo/notes.md",
            Some(CallStatus::Refused),
        ),
        (ToolResult, "Write", refusal, Some(CallStatus::Refused)),
        (
            ToolCall,
            "Bash",
            "cargo test -p demo",
            Some(CallStatus::Failed),
        ),
        (
            ToolResult,
            "Bash",
            "test parse ... FAILED\n1 failed",
            Some(CallStatus::Failed),
        ),
        (
            ToolCall,
            "Edit",
            "/work/demo/src/lib.rs",
            Some(CallStatus::Failed),
        ),
        (
            ToolResult,
            "Edit",
            "String to replace not found in file.",
            Some(CallStatus::Failed),
        ),
        (ToolCall, "Grep", "parse", done),
        (ToolResult, "Grep", "Found 2 lines", done),
        (ToolCall, "Task", "Survey the parser", done),
        (ToolResult, "Task", "Done (3 tool uses)", done),
        (ToolCall, "WebFetch", "https://example.com/spec", done),
        (ToolResult, "WebFetch", "Received 3.1KB (200)", done),
        (Notice, "", COMPACTED, None),
        (User, "", "/model demo", None),
        (ToolResult, "", "Set model to demo", None),
        (Notice, "", THINKING, None),
        (Assistant, "", "Done.", None),
        (Notice, "", "Background task finished", None),
    ];
    assert_eq!(got, want);
}

#[test]
fn convo_claude_never_shows_prompts_bodies_or_thinking() {
    let msgs = whole();
    assert!(!msgs.is_empty());
    for m in &msgs {
        for mark in HIDDEN {
            let all = format!("{}|{}|{}", m.text, m.tool, m.call_id);
            assert!(!all.contains(mark), "{mark} reached a message: {m:?}");
        }
        if matches!(m.role, ToolCall | Notice) {
            assert!(
                !m.text.contains('\n') && m.text.len() <= LINE_BYTES,
                "{m:?}"
            );
        }
    }
    // the fixture does hold every marker, so the check above can fail
    for mark in HIDDEN {
        assert!(FIXTURE.contains(mark), "{mark}");
    }
}

#[test]
fn convo_claude_is_the_same_however_the_bytes_arrive() {
    let want = whole();
    let bytes = FIXTURE.as_bytes();
    for size in [1, 7, 64, 333] {
        let chunks: Vec<&[u8]> = bytes.chunks(size).collect();
        assert_eq!(
            fold_in(&chunks, &mut ConvoFold::from_start()),
            want,
            "chunks of {size}"
        );
    }
    let seqs: Vec<u64> = want.iter().map(|m| m.seq).collect();
    assert!(
        seqs.windows(2).all(|w| w[0] < w[1]),
        "seq only grows: {seqs:?}"
    );
    for m in &want {
        let at = line_of(m.seq) as usize;
        assert!(
            at == 0 || bytes[at - 1] == b'\n',
            "seq {} names a line start",
            m.seq
        );
    }
}

#[test]
fn convo_claude_read_from_the_middle_keeps_numbers_and_hides_orphan_results() {
    let all = whole();
    // start inside the Read call's line: its result arrives without it
    let cut = FIXTURE.find("toolu_read\",\"name\"").unwrap() as u64;
    let mut st = ConvoFold::from(cut);
    let tail = fold_in(&[&FIXTURE.as_bytes()[cut as usize..]], &mut st);
    assert_eq!(st.at, FIXTURE.len() as u64);
    let orphan = &tail[0];
    assert_eq!(
        (
            orphan.role,
            orphan.tool.as_str(),
            orphan.text.as_str(),
            orphan.truncated
        ),
        (ToolResult, "", "", false)
    );
    for m in &tail[1..] {
        assert_eq!(
            Some(m),
            all.iter().find(|a| a.seq == m.seq),
            "same message, same number"
        );
    }
}

#[test]
fn convo_claude_caps_and_expands_a_long_result() {
    let out: String = (0..100)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\\n");
    let call = r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t9","name":"Bash","input":{"command":"seq 100"}}]}}"#;
    let result = format!(
        r#"{{"type":"user","message":{{"content":[{{"tool_use_id":"t9","type":"tool_result","content":"{out}"}}]}}}}"#
    );
    let text = format!(
        "{call}\n{result}\n{}\n",
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"x"}]}}"#
    );
    let msgs = fold_in(&[text.as_bytes()], &mut ConvoFold::from_start());
    let r = &msgs[1];
    assert_eq!((r.text.lines().count(), r.truncated), (40, true));

    // expanding: fold that one line again with the call seeded
    let at = line_of(r.seq);
    let line_end = text[at as usize..].find('\n').unwrap() + at as usize + 1;
    let mut st = ConvoFold::from_boundary(at);
    st.open_call(OpenCall {
        id: "t9".into(),
        seq: msgs[0].seq,
        tool: "Bash".into(),
    });
    let mut held = Held(vec![msgs[0].clone()]);
    convo_fold(
        &text.as_bytes()[at as usize..line_end],
        &mut st,
        &ConvoCaps::EXPANDED,
        &mut held,
    );
    let full = held.0.iter().find(|m| m.seq == r.seq).unwrap();
    assert_eq!((full.text.lines().count(), full.truncated), (100, false));
}

#[test]
fn convo_claude_caps_a_long_answer() {
    let long = "w".repeat(20 * 1024);
    let line = format!(
        r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"{long}"}}]}}}}"#
    );
    let msgs = fold_in(
        &[format!("{line}\n").as_bytes()],
        &mut ConvoFold::from_start(),
    );
    assert_eq!(
        (msgs[0].text.len(), msgs[0].truncated, msgs[0].full_len),
        (16 * 1024, true, 20 * 1024)
    );
}

#[test]
fn convo_claude_numbers_300_blocks_of_one_record_apart() {
    let blocks: Vec<String> = (0..300)
        .map(|i| format!(r#"{{"type":"text","text":"part {i}"}}"#))
        .collect();
    let said = format!(
        r#"{{"type":"assistant","message":{{"content":[{}]}}}}"#,
        blocks.join(",")
    );
    let typed = format!(
        r#"{{"type":"user","message":{{"content":[{}]}}}}"#,
        blocks.join(",")
    );
    let text = format!("{said}\n{typed}\n");
    let msgs = fold_in(&[text.as_bytes()], &mut ConvoFold::from_start());
    assert_eq!(msgs.len(), 301);
    let seqs: Vec<u64> = msgs.iter().map(|m| m.seq).collect();
    assert!(seqs.windows(2).all(|w| w[0] < w[1]), "{seqs:?}");
    assert_eq!(msgs[299].text, "part 299");
}
