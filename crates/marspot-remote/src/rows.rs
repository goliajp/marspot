//! What the shell's control socket says, as the wire's collections: a
//! pane row from `events.subscribe`, a message from `convo.*`, and the
//! pane table that numbers each row's changes for a client's cursor.

use std::collections::VecDeque;

use marspot_json::Value;
use marspot_remote_proto::{CallStatus, ConvoMsg, Cursor, PaneKind, PaneRow, PaneState, Role};

use crate::ctl::big;

fn agent(name: Option<&str>) -> u8 {
    match name {
        Some("claude") => 1,
        Some("codex") => 2,
        Some("gemini") => 3,
        Some("kimi") => 4,
        _ => 0,
    }
}

fn state(label: &str, dormant: bool) -> PaneState {
    if dormant {
        return PaneState::Dormant;
    }
    match label {
        "busy:tool_awaiting_approval" => PaneState::AwaitingApproval,
        l if l.starts_with("busy:") => PaneState::Busy,
        "awaiting_user" | "empty" => PaneState::Idle,
        "dormant" => PaneState::Dormant,
        _ => PaneState::Other(0),
    }
}

/// `w(<window>,<x>,<y>)` to its window number.
fn window(cell: Option<&str>) -> u64 {
    cell.and_then(|c| c.strip_prefix("w(")?.split(',').next()?.parse().ok()).unwrap_or(0)
}

/// One row of the shell's pane list, at `order` in it.
pub fn pane_row(v: &Value, order: u32) -> Option<PaneRow> {
    let id = v.get("id")?.i64().filter(|i| *i > 0)? as u64;
    let shadow = v.get("shadow").and_then(Value::bool) == Some(true);
    let agent_name = v.str_at("agent");
    let cwd = v.str_at("cwd").unwrap_or("");
    Some(PaneRow {
        id,
        window: window(v.str_at("cell")),
        parent: v.get("parent").and_then(Value::i64).map(|p| p as u64),
        order,
        name: v.str_at("name").unwrap_or("").into(),
        title: cwd.rsplit('/').next().unwrap_or("").into(),
        kind: if shadow {
            PaneKind::Shadow
        } else if agent_name.is_some() {
            PaneKind::Agent
        } else {
            PaneKind::Shell
        },
        agent: agent(agent_name),
        state: state(v.str_at("state").unwrap_or(""), v.get("dormant").and_then(Value::bool) == Some(true)),
        badges: Vec::new(),
        session: v.str_at("session").unwrap_or("").into(),
        rev: 0,
    })
}

pub fn convo_msg(v: &Value) -> ConvoMsg {
    ConvoMsg {
        seq: big(v, "seq"),
        role: match v.str_at("role") {
            Some("user") => Role::User,
            Some("assistant") => Role::Assistant,
            Some("tool_call") => Role::ToolCall,
            Some("tool_result") => Role::ToolResult,
            _ => Role::Notice,
        },
        at: v.get("at").and_then(Value::i64).unwrap_or(0).max(0) as u64,
        text: v.str_at("text").unwrap_or("").into(),
        tool: v.str_at("tool").unwrap_or("").into(),
        call_id: v.str_at("call_id").unwrap_or("").into(),
        status: v.str_at("status").map(|s| match s {
            "running" => CallStatus::Running,
            "done" => CallStatus::Done,
            "failed" => CallStatus::Failed,
            _ => CallStatus::Refused,
        }),
        truncated: v.get("truncated").and_then(Value::bool) == Some(true),
        full_len: v.get("full_len").and_then(Value::i64).unwrap_or(0).max(0) as u64,
    }
}

pub fn convo_msgs(v: &Value) -> Vec<ConvoMsg> {
    v.get("msgs").map(|m| m.arr().iter().map(convo_msg).collect()).unwrap_or_default()
}

/// Changes of rows kept for cursors: past it, an older cursor gets a
/// snapshot.
pub const CHANGES: usize = 1024;

/// The pane rows one client follows, each stamped with the change
/// number it last changed at.
pub struct Panes {
    pub epoch: u64,
    rev: u64,
    rows: Vec<PaneRow>,
    gone: VecDeque<(u64, u64)>,
    /// The newest change a dropped `gone` entry had.
    dropped: u64,
}

impl Panes {
    pub fn new(epoch: u64) -> Panes {
        Panes { epoch, rev: 0, rows: Vec::new(), gone: VecDeque::new(), dropped: 0 }
    }

    pub fn cursor(&self) -> Cursor {
        Cursor { epoch: self.epoch, rev: self.rev }
    }

    pub fn rows(&self) -> &[PaneRow] {
        &self.rows
    }

    /// Take the shell's list; the rows that are new or changed, and the
    /// ids of rows that are gone.
    pub fn update(&mut self, list: &Value) -> (Vec<PaneRow>, Vec<u64>) {
        let now: Vec<PaneRow> = list.arr().iter().enumerate().filter_map(|(i, v)| pane_row(v, i as u32)).take(marspot_remote_proto::caps::PANES).collect();
        let mut changed = Vec::new();
        let mut next = Vec::with_capacity(now.len());
        for mut r in now {
            match self.rows.iter().find(|o| o.id == r.id) {
                Some(o) if PaneRow { rev: 0, ..o.clone() } == r => r.rev = o.rev,
                _ => {
                    self.rev += 1;
                    r.rev = self.rev;
                    changed.push(r.clone());
                }
            }
            next.push(r);
        }
        let gone: Vec<u64> = self.rows.iter().filter(|o| !next.iter().any(|r| r.id == o.id)).map(|o| o.id).collect();
        for id in &gone {
            self.rev += 1;
            if self.gone.len() == CHANGES
                && let Some((r, _)) = self.gone.pop_front()
            {
                self.dropped = r;
            }
            self.gone.push_back((self.rev, *id));
        }
        self.rows = next;
        (changed, gone)
    }

    /// What changed after `c`; None when `c` is of another epoch or
    /// older than what is kept, and a snapshot is due.
    pub fn since(&self, c: Cursor) -> Option<(Vec<PaneRow>, Vec<u64>)> {
        if c.epoch != self.epoch || c.rev < self.dropped || c.rev > self.rev {
            return None;
        }
        let rows = self.rows.iter().filter(|r| r.rev > c.rev).cloned().collect();
        Some((rows, self.gone.iter().filter(|(r, _)| *r > c.rev).map(|(_, id)| *id).collect()))
    }
}

#[cfg(test)]
#[path = "rows_tests.rs"]
mod tests;
