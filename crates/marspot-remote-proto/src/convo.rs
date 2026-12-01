//! One agent conversation (`convo/<session>`): messages in order, each
//! with a sequence number that only grows.

use crate::caps::{self, Limit, cut_bytes, cut_lines, first_line};
use crate::wire::{Body, DecodeError, Fields, text, uint};

/// Values are frozen; one this side does not know is kept as its
/// number and shown as a one-line notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    User,
    Assistant,
    ToolCall,
    ToolResult,
    Notice,
    Other(u64),
}

impl Role {
    fn wire(self) -> u64 {
        match self {
            Role::User => 1,
            Role::Assistant => 2,
            Role::ToolCall => 3,
            Role::ToolResult => 4,
            Role::Notice => 5,
            Role::Other(n) => n,
        }
    }
    fn of(n: u64) -> Self {
        match n {
            1 => Role::User,
            2 => Role::Assistant,
            3 => Role::ToolCall,
            4 => Role::ToolResult,
            5 => Role::Notice,
            n => Role::Other(n),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallStatus {
    Running,
    Done,
    Failed,
    Refused,
    Other(u64),
}

impl CallStatus {
    fn wire(self) -> u64 {
        match self {
            CallStatus::Running => 1,
            CallStatus::Done => 2,
            CallStatus::Failed => 3,
            CallStatus::Refused => 4,
            CallStatus::Other(n) => n,
        }
    }
    fn of(n: u64) -> Self {
        match n {
            1 => CallStatus::Running,
            2 => CallStatus::Done,
            3 => CallStatus::Failed,
            4 => CallStatus::Refused,
            n => CallStatus::Other(n),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConvoMsg {
    pub seq: u64,
    pub role: Role,
    /// Unix seconds; 0 when the record had no time.
    pub at: u64,
    pub text: String,
    pub tool: String,
    pub call_id: String,
    /// Tool calls and their results only.
    pub status: Option<CallStatus>,
    pub truncated: bool,
    /// The text's length before it was cut; 0 when it was not.
    pub full_len: u64,
}

const SEQ: u64 = 1;
const ROLE: u64 = 2;
const AT: u64 = 3;
const TEXT: u64 = 4;
const TOOL: u64 = 5;
const CALL: u64 = 6;
const STATUS: u64 = 7;
const TRUNCATED: u64 = 8;
const FULL_LEN: u64 = 9;

/// `text` as `role` may carry it under `limit`.
pub fn capped(role: Role, text: &str, limit: Limit) -> &str {
    let expanded = limit == Limit::Expanded;
    match role {
        Role::User | Role::Assistant => cut_bytes(
            text,
            if expanded {
                caps::ANSWER_BYTES_EXPANDED
            } else {
                caps::ANSWER_BYTES
            },
        ),
        Role::ToolResult if expanded => cut_bytes(text, caps::RESULT_BYTES_EXPANDED),
        Role::ToolResult => cut_bytes(cut_lines(text, caps::RESULT_LINES), caps::RESULT_BYTES),
        Role::ToolCall | Role::Notice | Role::Other(_) => {
            cut_bytes(first_line(text), caps::LINE_BYTES)
        }
    }
}

impl ConvoMsg {
    pub(crate) fn encode(&self, b: &mut Body, limit: Limit) {
        let shown = capped(self.role, &self.text, limit);
        let cut = shown.len() < self.text.len();
        b.uint(SEQ, self.seq);
        b.uint(ROLE, self.role.wire());
        b.uint_nz(AT, self.at);
        b.text(TEXT, shown);
        b.text(TOOL, cut_bytes(&self.tool, caps::TOOL_NAME_BYTES));
        b.text(CALL, cut_bytes(&self.call_id, caps::TOOL_NAME_BYTES));
        b.opt_uint(STATUS, self.status.map(CallStatus::wire));
        b.flag(TRUNCATED, self.truncated || cut);
        let full = if cut {
            self.full_len.max(self.text.len() as u64)
        } else {
            self.full_len
        };
        b.uint_nz(FULL_LEN, full);
    }

    /// The bytes this message takes in a body, as encoded under `limit`.
    pub(crate) fn encoded_len(&self, limit: Limit) -> usize {
        let mut b = Body::default();
        self.encode(&mut b, limit);
        b.buf.len() + 8
    }

    pub(crate) fn decode(body: &[u8]) -> Result<Self, DecodeError> {
        let mut m = ConvoMsg {
            seq: 0,
            role: Role::Other(0),
            at: 0,
            text: String::new(),
            tool: String::new(),
            call_id: String::new(),
            status: None,
            truncated: false,
            full_len: 0,
        };
        for f in Fields::new(body) {
            let (tag, c) = f?;
            match tag {
                SEQ => m.seq = uint(c)?,
                ROLE => m.role = Role::of(uint(c)?),
                AT => m.at = uint(c)?,
                TEXT => m.text = text(c)?,
                TOOL => m.tool = text(c)?,
                CALL => m.call_id = text(c)?,
                STATUS => m.status = Some(CallStatus::of(uint(c)?)),
                TRUNCATED => m.truncated = uint(c)? != 0,
                FULL_LEN => m.full_len = uint(c)?,
                _ => {}
            }
        }
        Ok(m)
    }
}
