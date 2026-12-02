//! A decoded message as the JSON the page reads.  Numbers that need all
//! 64 bits (epochs, revisions, message numbers) are decimal strings.

use marspot_json::Value;
use marspot_remote_proto::{CallStatus, ConvoMsg, Cursor, DeskReason, Msg, PaneKind, PaneRow, PaneState, Role};

fn obj(kv: Vec<(&str, Value)>) -> Value {
    Value::Obj(kv.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

fn big(n: u64) -> Value {
    n.to_string().into()
}

fn small(n: u64) -> Value {
    // pane ids, windows and orders are far below 2^53
    (n as i64).into()
}

fn cursor(c: Cursor) -> Value {
    obj(vec![("epoch", big(c.epoch)), ("rev", big(c.rev))])
}

fn kind(k: PaneKind) -> &'static str {
    match k {
        PaneKind::Shell => "shell",
        PaneKind::Agent => "agent",
        PaneKind::Shadow => "shadow",
        PaneKind::Other(_) => "other",
    }
}

fn agent(a: u8) -> &'static str {
    match a {
        1 => "claude",
        2 => "codex",
        3 => "gemini",
        4 => "kimi",
        _ => "",
    }
}

fn state(s: PaneState) -> (&'static str, &'static str) {
    match s {
        PaneState::Busy => ("busy", ""),
        PaneState::AwaitingApproval => ("awaiting_approval", ""),
        PaneState::Asked => ("asked", ""),
        PaneState::Idle => ("idle", ""),
        PaneState::Dormant => ("dormant", ""),
        PaneState::NeedsDesk(r) => (
            "needs_desk",
            match r {
                DeskReason::UnknownDialog => "unknown_dialog",
                DeskReason::Login => "login",
                DeskReason::UpdatePrompt => "update_prompt",
                DeskReason::Other(_) => "other",
            },
        ),
        PaneState::Other(_) => ("other", ""),
    }
}

fn row(r: &PaneRow) -> Value {
    let (st, reason) = state(r.state);
    let badges = r.badges.iter().map(|b| obj(vec![("text", b.text.as_str().into()), ("rgba", small(u64::from(b.rgba)))])).collect();
    obj(vec![
        ("id", small(r.id)),
        ("window", small(r.window)),
        ("parent", r.parent.map_or(Value::Null, small)),
        ("order", small(u64::from(r.order))),
        ("name", r.name.as_str().into()),
        ("title", r.title.as_str().into()),
        ("kind", kind(r.kind).into()),
        ("agent", agent(r.agent).into()),
        ("state", st.into()),
        ("reason", reason.into()),
        ("badges", Value::Arr(badges)),
        ("session", r.session.as_str().into()),
    ])
}

fn role(r: Role) -> &'static str {
    match r {
        Role::User => "user",
        Role::Assistant => "assistant",
        Role::ToolCall => "tool_call",
        Role::ToolResult => "tool_result",
        Role::Notice | Role::Other(_) => "notice",
    }
}

fn status(s: CallStatus) -> &'static str {
    match s {
        CallStatus::Running => "running",
        CallStatus::Done => "done",
        CallStatus::Failed => "failed",
        CallStatus::Refused => "refused",
        CallStatus::Other(_) => "other",
    }
}

fn msg(m: &ConvoMsg) -> Value {
    obj(vec![
        ("seq", big(m.seq)),
        ("role", role(m.role).into()),
        ("at", small(m.at)),
        ("text", m.text.as_str().into()),
        ("tool", m.tool.as_str().into()),
        ("call_id", m.call_id.as_str().into()),
        ("status", m.status.map_or(Value::Null, |s| status(s).into())),
        ("truncated", m.truncated.into()),
        ("full_len", big(m.full_len)),
    ])
}

fn msgs(v: &[ConvoMsg]) -> Value {
    Value::Arr(v.iter().map(msg).collect())
}

fn rows(v: &[PaneRow]) -> Value {
    Value::Arr(v.iter().map(row).collect())
}

/// `m` as one JSON object with a `t` naming its kind.
pub fn to_json(m: &Msg) -> String {
    let v = match m {
        Msg::Hello { min_compat, current } => obj(vec![("t", "hello".into()), ("min", small(u64::from(*min_compat))), ("cur", small(u64::from(*current)))]),
        Msg::PanesSnapshot { cursor: c, rows: r } => obj(vec![("t", "panes".into()), ("snapshot", true.into()), ("cursor", cursor(*c)), ("rows", rows(r)), ("gone", Value::Arr(Vec::new()))]),
        Msg::PanesDelta { cursor: c, rows: r, gone } => obj(vec![
            ("t", "panes".into()),
            ("snapshot", false.into()),
            ("cursor", cursor(*c)),
            ("rows", rows(r)),
            ("gone", Value::Arr(gone.iter().map(|g| small(*g)).collect())),
        ]),
        Msg::ConvoSnapshot { session, cursor: c, msgs: m, older } => {
            obj(vec![("t", "convo".into()), ("kind", "snapshot".into()), ("session", session.as_str().into()), ("cursor", cursor(*c)), ("older", (*older).into()), ("msgs", msgs(m))])
        }
        Msg::ConvoDelta { session, cursor: c, msgs: m } => {
            obj(vec![("t", "convo".into()), ("kind", "delta".into()), ("session", session.as_str().into()), ("cursor", c.map_or(Value::Null, cursor)), ("msgs", msgs(m))])
        }
        Msg::ConvoPage { req, session, msgs: m, older, expanded } => obj(vec![
            ("t", "convo".into()),
            ("kind", "page".into()),
            ("req", big(*req)),
            ("session", session.as_str().into()),
            ("older", (*older).into()),
            ("expanded", (*expanded).into()),
            ("msgs", msgs(m)),
        ]),
        Msg::Refused { req, code, text } => obj(vec![("t", "refused".into()), ("req", big(*req)), ("code", small(*code)), ("text", text.as_str().into())]),
        // requests are the device's own, never sent to it
        Msg::Subscribe { .. } | Msg::Unsubscribe { .. } | Msg::ConvoRead { .. } | Msg::Unknown { .. } => obj(vec![("t", "unknown".into())]),
    };
    v.to_json()
}
