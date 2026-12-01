//! A folded Claude record sent through the remote wire format: what
//! arrives is what the fold produced, and none of what the fold hides
//! is anywhere in the bytes.

use marspot_adapters::claude::convo::convo_fold;
use marspot_agent::types::convo::{
    self as fold, CallStatus, ConvoCaps, ConvoFold, ConvoMsg, ConvoRole, ConvoSink,
};
use marspot_remote_proto as wire;

const FIXTURE: &str = include_str!("../src/claude/fixtures/convo_session.jsonl");

#[derive(Default)]
struct Held(Vec<ConvoMsg>);

impl ConvoSink for Held {
    fn message(&mut self, m: ConvoMsg) {
        self.0.push(m);
    }
    fn status(&mut self, seq: u64, s: CallStatus) {
        if let Some(m) = self.0.iter_mut().find(|m| m.seq == seq) {
            m.status = Some(s);
        }
    }
}

fn to_wire(m: &ConvoMsg) -> wire::ConvoMsg {
    wire::ConvoMsg {
        seq: m.seq,
        role: match m.role {
            ConvoRole::User => wire::Role::User,
            ConvoRole::Assistant => wire::Role::Assistant,
            ConvoRole::ToolCall => wire::Role::ToolCall,
            ConvoRole::ToolResult => wire::Role::ToolResult,
            ConvoRole::Notice => wire::Role::Notice,
        },
        at: m.at,
        text: m.text.clone(),
        tool: m.tool.clone(),
        call_id: m.call_id.clone(),
        status: m.status.map(|s| match s {
            CallStatus::Running => wire::CallStatus::Running,
            CallStatus::Done => wire::CallStatus::Done,
            CallStatus::Failed => wire::CallStatus::Failed,
            CallStatus::Refused => wire::CallStatus::Refused,
        }),
        truncated: m.truncated,
        full_len: m.full_len,
    }
}

#[test]
fn the_folds_caps_are_the_wires() {
    let (d, e) = (ConvoCaps::DEFAULT, ConvoCaps::EXPANDED);
    assert_eq!(d.answer_bytes, wire::caps::ANSWER_BYTES);
    assert_eq!(e.answer_bytes, wire::caps::ANSWER_BYTES_EXPANDED);
    assert_eq!(d.result_lines, Some(wire::caps::RESULT_LINES));
    assert_eq!(e.result_lines, None);
    assert_eq!(d.result_bytes, wire::caps::RESULT_BYTES);
    assert_eq!(e.result_bytes, wire::caps::RESULT_BYTES_EXPANDED);
    assert_eq!(fold::LINE_BYTES, wire::caps::LINE_BYTES);
}

#[test]
fn a_folded_record_crosses_the_wire_unchanged_and_hides_what_it_hid() {
    let mut held = Held::default();
    convo_fold(
        FIXTURE.as_bytes(),
        &mut ConvoFold::from_start(),
        &ConvoCaps::DEFAULT,
        &mut held,
    );
    let sent: Vec<wire::ConvoMsg> = held.0.iter().map(to_wire).collect();
    assert!(sent.len() > 10, "{} messages", sent.len());

    let snap = wire::Msg::ConvoSnapshot {
        session: "demo".into(),
        cursor: wire::Cursor { epoch: 1, rev: 1 },
        msgs: sent.clone(),
        older: false,
    };
    let mut bytes = Vec::new();
    wire::encode(&snap, &mut bytes);
    let (got, used) = wire::decode(&bytes).unwrap().unwrap();
    assert_eq!(used, bytes.len());
    assert_eq!(got, snap, "the fold's output is already within every cap");

    for mark in [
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
        "GREP_MARK",
        "AGENT_MARK",
        "AGENT_PROMPT_MARK",
        "FETCH_MARK",
        "FETCH_PROMPT_MARK",
    ] {
        assert!(FIXTURE.contains(mark));
        assert!(
            !bytes.windows(mark.len()).any(|w| w == mark.as_bytes()),
            "{mark} is in the encoded snapshot"
        );
    }
}
