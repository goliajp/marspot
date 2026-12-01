//! The messages, their frozen type numbers, and the cursor that makes
//! a subscription incremental.

use crate::convo::ConvoMsg;
use crate::pane::PaneRow;

mod decode;
mod encode;

pub use decode::decode;
pub use encode::encode;

/// A collection a client can subscribe to.  Values are frozen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coll {
    Panes,
    Convo,
    Prompts,
    Helpers,
    Quota,
    Sched,
    Notices,
    Other(u64),
}

impl Coll {
    fn wire(self) -> u64 {
        match self {
            Coll::Panes => 1,
            Coll::Convo => 2,
            Coll::Prompts => 3,
            Coll::Helpers => 4,
            Coll::Quota => 5,
            Coll::Sched => 6,
            Coll::Notices => 7,
            Coll::Other(n) => n,
        }
    }
    fn of(n: u64) -> Self {
        match n {
            1 => Coll::Panes,
            2 => Coll::Convo,
            3 => Coll::Prompts,
            4 => Coll::Helpers,
            5 => Coll::Quota,
            6 => Coll::Sched,
            7 => Coll::Notices,
            n => Coll::Other(n),
        }
    }
}

/// The newest change a side has of a collection.  `epoch` changes when
/// the sending process restarts; a cursor of another epoch is stale and
/// is answered with a snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cursor {
    pub epoch: u64,
    pub rev: u64,
}

/// Why a request was turned down.
pub mod refusal {
    pub const UNKNOWN_SESSION: u64 = 1;
    pub const BAD_REQUEST: u64 = 2;
    pub const READ_ONLY: u64 = 3;
    pub const TOO_MANY: u64 = 4;
    pub const VERSION: u64 = 5;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Msg {
    /// Both sides, first: the protocol versions each can speak.
    Hello {
        min_compat: u32,
        current: u32,
    },
    /// `session` names the conversation for `Coll::Convo`; a cursor
    /// still in the sender's change ring gets only what came after it.
    Subscribe {
        coll: Coll,
        session: String,
        cursor: Option<Cursor>,
    },
    Unsubscribe {
        coll: Coll,
        session: String,
    },
    /// A page of messages before `before` (the newest page without
    /// it), or the one message `expand` in full.
    ConvoRead {
        req: u64,
        session: String,
        before: Option<u64>,
        limit: u32,
        expand: Option<u64>,
    },
    PanesSnapshot {
        cursor: Cursor,
        rows: Vec<PaneRow>,
    },
    PanesDelta {
        cursor: Cursor,
        rows: Vec<PaneRow>,
        gone: Vec<u64>,
    },
    /// The newest messages; `older` when there are messages before them.
    ConvoSnapshot {
        session: String,
        cursor: Cursor,
        msgs: Vec<ConvoMsg>,
        older: bool,
    },
    /// New messages and new versions of changed ones.  A delta too big
    /// for one frame is split; only the last part carries the cursor.
    ConvoDelta {
        session: String,
        cursor: Option<Cursor>,
        msgs: Vec<ConvoMsg>,
    },
    ConvoPage {
        req: u64,
        session: String,
        msgs: Vec<ConvoMsg>,
        older: bool,
        expanded: bool,
    },
    Refused {
        req: u64,
        code: u64,
        text: String,
    },
    /// A frame type this side does not know, skipped.
    Unknown {
        ty: u16,
    },
}

mod ty {
    pub const HELLO: u16 = 1;
    pub const SUBSCRIBE: u16 = 2;
    pub const UNSUBSCRIBE: u16 = 3;
    pub const CONVO_READ: u16 = 4;
    pub const PANES_SNAPSHOT: u16 = 16;
    pub const PANES_DELTA: u16 = 17;
    pub const CONVO_SNAPSHOT: u16 = 18;
    pub const CONVO_DELTA: u16 = 19;
    pub const CONVO_PAGE: u16 = 20;
    pub const REFUSED: u16 = 21;
}

// field tags shared by every message, read whatever the type: a new
// field takes a number no message uses yet, so an older reader skips it
const T_A: u64 = 1;
const T_B: u64 = 2;
const T_SESSION: u64 = 3;
const T_CURSOR: u64 = 4;
const T_ROW: u64 = 5;
const T_GONE: u64 = 6;
const T_MSG: u64 = 7;
const T_OLDER: u64 = 8;
const T_EXPANDED: u64 = 9;
const T_REQ: u64 = 10;
const T_TEXT: u64 = 11;
const T_BEFORE: u64 = 12;
const T_LIMIT: u64 = 13;
const T_EXPAND: u64 = 14;


