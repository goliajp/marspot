//! Claude Code's session record read as a conversation.
//!
//! Each content block of a record is one message, numbered by the
//! record's offset (`seq_of`).  Left out, always: sub-agent records
//! (`isSidechain`), records the harness wrote for the model (`isMeta`,
//! the compaction summary, `<system-reminder>` blocks, hook output,
//! attachments), a thinking block's text (it becomes the terminal's
//! folded `Thinking…` line), and the bodies a tool call carries.

use marspot_agent::types::convo::{
    CallStatus, ConvoCaps, ConvoFold, ConvoMsg, ConvoRole, ConvoSink, MAX_BLOCKS, OpenCall,
    cap_text, seq_of,
};
use marspot_json::Value;

use super::convo_text::{Typed, one_line, text_of, typed};
use super::convo_tools::{call_line, result_text};
use super::text::{record_time, top_level_str};

/// The folded line the terminal shows for a thinking block.
pub const THINKING: &str = "Thinking…";
pub const COMPACTED: &str = "Conversation compacted";

/// Fold the bytes appended to one record file into messages, moving
/// `st` forward.  `appended` starts at `st.at`; only whole lines are
/// folded, the way `claude::fold` does.
pub fn convo_fold(appended: &[u8], st: &mut ConvoFold, caps: &ConvoCaps, out: &mut dyn ConvoSink) {
    let mut rest = appended;
    if st.mid_record {
        let Some(nl) = rest.iter().position(|b| *b == b'\n') else {
            st.at += rest.len() as u64;
            return;
        };
        st.at += nl as u64 + 1;
        st.mid_record = false;
        rest = &rest[nl + 1..];
    }
    while let Some(nl) = rest.iter().position(|b| *b == b'\n') {
        if let Ok(line) = std::str::from_utf8(&rest[..nl]) {
            record(line, st, caps, out);
        }
        st.at += nl as u64 + 1;
        rest = &rest[nl + 1..];
    }
}

struct Cx<'a> {
    line_at: u64,
    at: u64,
    caps: &'a ConvoCaps,
}

impl Cx<'_> {
    fn msg(&self, block: usize, role: ConvoRole, text: String) -> ConvoMsg {
        ConvoMsg {
            seq: seq_of(self.line_at, block),
            role,
            at: self.at,
            text,
            tool: String::new(),
            call_id: String::new(),
            status: None,
            truncated: false,
            full_len: 0,
        }
    }

    fn capped(&self, block: usize, role: ConvoRole, text: &str) -> ConvoMsg {
        let (text, truncated, full_len) = cap_text(text, self.caps.answer_bytes, None);
        ConvoMsg {
            truncated,
            full_len,
            ..self.msg(block, role, text)
        }
    }
}

fn record(line: &str, st: &mut ConvoFold, caps: &ConvoCaps, out: &mut dyn ConvoSink) {
    let kind = top_level_str(line, "type");
    if !matches!(kind, Some("user" | "assistant" | "system")) {
        return;
    }
    let Ok(v) = marspot_json::parse(line) else {
        return;
    };
    let flag = |k: &str| v.get(k).and_then(Value::bool) == Some(true);
    if flag("isSidechain") || flag("isMeta") || flag("isCompactSummary") {
        return;
    }
    let cx = Cx {
        line_at: st.at,
        at: record_time(&v).unwrap_or(0),
        caps,
    };
    let content = v.at(&["message", "content"]);
    let blocks = content.map_or(0, |c| c.arr().len());
    if blocks >= MAX_BLOCKS {
        let text = format!("A record of {blocks} blocks is not shown");
        out.message(cx.msg(0, ConvoRole::Notice, text));
        return;
    }
    match kind {
        Some("user") => user(&v, content, &cx, st, out),
        Some("assistant") if flag("isApiErrorMessage") => {
            let text = one_line(&text_of(content));
            if !text.is_empty() {
                out.message(cx.msg(0, ConvoRole::Notice, text));
            }
        }
        Some("assistant") => assistant(content, &cx, st, out),
        _ if v.str_at("subtype") == Some("compact_boundary") => {
            out.message(cx.msg(0, ConvoRole::Notice, COMPACTED.into()));
        }
        _ => {}
    }
}

fn assistant(content: Option<&Value>, cx: &Cx<'_>, st: &mut ConvoFold, out: &mut dyn ConvoSink) {
    for (i, b) in content.map(Value::arr).unwrap_or(&[]).iter().enumerate() {
        match b.str_at("type").unwrap_or("") {
            "text" => {
                let text = b.str_at("text").unwrap_or("").trim();
                if !text.is_empty() && text != "(no content)" {
                    out.message(cx.capped(i, ConvoRole::Assistant, text));
                }
            }
            "thinking" | "redacted_thinking" => {
                out.message(cx.msg(i, ConvoRole::Notice, THINKING.into()))
            }
            "tool_use" => {
                let (name, id) = (b.str_at("name").unwrap_or(""), b.str_at("id").unwrap_or(""));
                let m = cx.msg(i, ConvoRole::ToolCall, call_line(name, b.get("input")));
                let m = ConvoMsg {
                    tool: name.into(),
                    call_id: id.into(),
                    status: Some(CallStatus::Running),
                    ..m
                };
                if !id.is_empty() {
                    st.open_call(OpenCall {
                        id: id.into(),
                        seq: m.seq,
                        tool: name.into(),
                    });
                }
                out.message(m);
            }
            _ => {}
        }
    }
}

fn user(
    v: &Value,
    content: Option<&Value>,
    cx: &Cx<'_>,
    st: &mut ConvoFold,
    out: &mut dyn ConvoSink,
) {
    if let Some(Value::Arr(blocks)) = content {
        for (i, b) in blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| b.str_at("type") == Some("tool_result"))
        {
            tool_result(i, b, v.get("toolUseResult"), cx, st, out);
        }
        if blocks
            .iter()
            .all(|b| b.str_at("type") == Some("tool_result"))
        {
            return;
        }
    }
    // a block index past any tool result in the same record
    let block = content.map_or(0, |c| c.arr().len());
    let raw = text_of(content);
    if v.at(&["origin", "kind"])
        .and_then(Value::str)
        .is_some_and(|k| k != "human")
    {
        let line = one_line(&super::convo_text::strip_reminders(&raw));
        if !line.is_empty() {
            out.message(cx.msg(block, ConvoRole::Notice, line));
        }
        return;
    }
    match typed(&raw) {
        Typed::Said(s) => out.message(cx.capped(block, ConvoRole::User, &s)),
        Typed::Output(s) => {
            let (text, truncated, full_len) =
                cap_text(&s, cx.caps.result_bytes, cx.caps.result_lines);
            out.message(ConvoMsg {
                truncated,
                full_len,
                ..cx.msg(block, ConvoRole::ToolResult, text)
            });
        }
        Typed::Notice(s) => out.message(cx.msg(block, ConvoRole::Notice, s)),
        Typed::Nothing => {}
    }
}

fn tool_result(
    i: usize,
    b: &Value,
    meta: Option<&Value>,
    cx: &Cx<'_>,
    st: &mut ConvoFold,
    out: &mut dyn ConvoSink,
) {
    let id = b.str_at("tool_use_id").unwrap_or("");
    let call = st.take_call(id);
    let tool = call.as_ref().map_or("", |c| c.tool.as_str());
    let first = one_line(&text_of(b.get("content")));
    let status =
        if first.contains("doesn't want to proceed") || first.contains("tool use was rejected") {
            CallStatus::Refused
        } else if b.get("is_error").and_then(Value::bool) == Some(true) {
            CallStatus::Failed
        } else {
            CallStatus::Done
        };
    let failed = status != CallStatus::Done;
    // without its call the tool is unknown, and so is whether its result
    // is a file's content: no text is shown, and it cannot be expanded
    // (an expander seeds the call with `open_call` first)
    let (text, truncated, full_len) = match call {
        Some(_) => result_text(tool, failed, b.get("content"), meta, cx.caps),
        None => (String::new(), false, 0),
    };
    if let Some(c) = &call {
        out.status(c.seq, status);
    }
    let m = cx.msg(i, ConvoRole::ToolResult, text);
    out.message(ConvoMsg {
        tool: tool.into(),
        call_id: id.into(),
        status: Some(status),
        truncated,
        full_len,
        ..m
    });
}

#[cfg(test)]
#[path = "convo_tests.rs"]
mod tests;
