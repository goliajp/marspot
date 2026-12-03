//! The facts the helper table is derived from (`table`), one a line of
//! the log (`records`).

use marspot_proc::ProcId;

use super::table::{Helper, Lost, Past, Started};

/// One fact about one helper.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Event {
    Started(Box<Started>),
    Preparing,
    TaskDelivered,
    ResultChanged,
    /// `sha`: the digest of its text.
    ResultDelivered { sha: String },
    InputSeen,
    IdleNoticed,
    /// `prompt`: the digest of the prompt it is at; empty: not known.
    BlockedNoticed { prompt: String },
    ExitedNoticed,
    /// A stop the rate held back; `blocked`: at a prompt.
    NoticeSuppressed { blocked: bool },
    AccountChanged(String),
    /// Its parent was handed to this agent.
    ParentAgent(ProcId),
    /// Its parent conversation goes on as this one.
    ConversationChanged(String),
    /// Seen at work again after it had finished, and the other way.
    TurnBegan,
    TurnEnded,
    /// It is under this pane now.
    Rooted(u64),
    BudgetExpired,
    /// Stopped at its usage limit (`stop_at`).
    LimitReached,
    /// `exited`: its session was gone; nobody closed it.
    Stopped { exited: bool },
    /// Everything the events before a rotation said, in one line.
    Carried(Box<Helper>),
    /// It went without a word to its parent, which is to be told.
    Lost(Box<Lost>),
    /// The parent was told of its loss, or will not be; `how` says which.
    LostTold { how: String },
    /// Its budget was given this many minutes more.
    Extended { minutes: u32 },
    /// It is in this conversation itself.
    OwnConv(String),
    /// It was reminded that its budget ends at this moment.
    Reminded { end_ms: u64 },
    /// A helper that stopped, kept by its conversation (`past`).
    Past(Box<Past>),
}

impl Event {
    pub fn started(s: Started) -> Self {
        Event::Started(Box::new(s))
    }

    pub fn word(&self) -> &'static str {
        match self {
            Event::Started(_) => "started",
            Event::Preparing => "preparing",
            Event::TaskDelivered => "task_delivered",
            Event::ResultChanged => "result_changed",
            Event::ResultDelivered { .. } => "result_delivered",
            Event::InputSeen => "input_seen",
            Event::IdleNoticed => "idle_noticed",
            Event::BlockedNoticed { .. } => "blocked_noticed",
            Event::ExitedNoticed => "exited_noticed",
            Event::NoticeSuppressed { .. } => "notice_suppressed",
            Event::AccountChanged(_) => "account_changed",
            Event::ParentAgent(_) => "parent_agent",
            Event::ConversationChanged(_) => "conversation_changed",
            Event::TurnBegan => "turn_began",
            Event::TurnEnded => "turn_ended",
            Event::Rooted(_) => "rooted",
            Event::BudgetExpired => "budget_expired",
            Event::LimitReached => "limit_reached",
            Event::Stopped { .. } => "stopped",
            Event::Carried(_) => "carried",
            Event::Lost(_) => "lost",
            Event::LostTold { .. } => "lost_told",
            Event::Extended { .. } => "extended",
            Event::OwnConv(_) => "own_conv",
            Event::Reminded { .. } => "reminded",
            Event::Past(_) => "past",
        }
    }
}
