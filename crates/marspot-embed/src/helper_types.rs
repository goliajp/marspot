//! The types of helpers: hosted sessions that work one task, write
//! their result to a file and end.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use crate::types::{AccountChoice, Agent, Class, Control, Inbound, Prompt, SessionId};

/// A helper's own session number.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct HelperId(pub u64);

/// What a helper hangs under: the host itself, or one of its sessions,
/// whose end ends the helper too.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Parent {
    Host,
    Session(SessionId),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelperSpec {
    pub parent: Parent,
    pub agent: Agent,
    /// always named by the host; never picked by the library
    pub model: String,
    pub account: AccountChoice,
    /// written to `task.md`
    pub task: String,
    pub cwd: PathBuf,
    /// `None`: the parent's, capped
    pub class: Option<Class>,
    pub stop_at: Option<u8>,
    pub resume: Option<String>,
    pub title: Option<String>,
    pub budget: Option<Duration>,
    /// echoed unchanged in `HelperState` and `HelperEnded`
    pub tag: Option<String>,
    /// launch flags from the allowlist only, as for a session
    pub args: Vec<String>,
    /// as for a session
    pub marspot_mcp: bool,
    pub inbound: Inbound,
    pub control: Control,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HelperState {
    Queued,
    Starting,
    Working,
    AwaitingApproval(Prompt),
    AwaitingInput,
    Ended,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EndWhy {
    Done,
    Stopped,
    StopAt { reading: u8 },
    ParentEnded,
    Idle,
    AgentExited { code: Option<i32> },
    /// its `budget` ran out
    Budget,
    Lost,
    /// its agent waited for input with its result written while `say()`s
    /// handed to it, these message ids, stayed untaken for the host's
    /// `unread_s`
    Unread { ids: Vec<String> },
}

/// Which helpers `Embed::helpers` lists: running, queued and ended
/// ones, all of them or those with one tag.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HelperFilter {
    pub tag: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HelperInfo {
    pub id: HelperId,
    pub parent: Parent,
    pub agent: Agent,
    pub model: Option<String>,
    pub account: Option<u8>,
    pub state: HelperState,
    pub started_at: SystemTime,
    pub first_line: Option<String>,
    /// as the spec gave it
    pub tag: Option<String>,
    /// set once it ended, for the 7 days or 256 runs it is kept
    pub ended: Option<EndWhy>,
    /// `result.md`, once it holds anything
    pub result: Option<PathBuf>,
}
