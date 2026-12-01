//! The types a host names sessions, agents and what they do by.

use std::path::PathBuf;
use std::time::SystemTime;

use crate::error::Error;
use crate::helper_types::{EndWhy, HelperId, HelperState};

/// `[a-z0-9-]{1,32}`: what a name of a host, a session or a helper
/// may be, since it becomes part of a peerbus address.
fn name_ok(s: &str) -> bool {
    (1..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The host's own name, chosen by the host; also its peerbus name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct HostName(String);

/// A hosted session's name; its peerbus name is `<host>.<name>`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SessionName(String);

macro_rules! named {
    ($t:ident, $what:literal) => {
        impl $t {
            pub fn new(s: &str) -> Result<$t, Error> {
                if name_ok(s) {
                    Ok($t(s.to_string()))
                } else {
                    Err(Error::BadName { what: $what, name: s.to_string() })
                }
            }
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }
    };
}
named!(HostName, "host name");
named!(SessionName, "session name");

/// The L3 session number: stable across host and machine restarts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(pub u64);

/// Whom a `say()` is for: a session or a helper, by its number.  Both
/// take it the same way, through the agent's own inbox.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Session(SessionId),
    Helper(HelperId),
}

impl From<SessionId> for Target {
    fn from(s: SessionId) -> Target {
        Target::Session(s)
    }
}

impl From<HelperId> for Target {
    fn from(h: HelperId) -> Target {
        Target::Helper(h)
    }
}

/// One `say()`; its delivery shows as a `SessionState` change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ticket(pub u64);

/// One approval prompt as it appeared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PromptId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Agent {
    Claude,
    Codex,
}

/// A permission class: an agent asks before acting, or does not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    Prompting,
    Bypass,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccountChoice {
    Auto,
    Profile(u8),
}

/// When a `say()` reaches the agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    /// after the turn in progress, if any
    Next,
    /// into the turn in progress
    Now,
    /// only while the agent waits for input; refused otherwise
    IfIdle,
}

/// Which `marspot-session` a hosted session runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionBinary {
    /// the installed app's `binaries/current/marspot-session`
    FollowApp,
    Fixed(PathBuf),
}

/// Where a message from outside the host to a hosted session goes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Inbound {
    /// into the agent's own inbox, as the sender asked
    #[default]
    Direct,
    /// to the host's inbox, naming the session; only the
    /// host's own `say()` reaches the agent.  Messages from the host and
    /// from its other sessions and helpers still go straight in.
    ///
    /// This covers the peerbus name `<host>.<session>` only.  The agent
    /// still registers itself in its account's session registry, as
    /// every Claude session does, with its own inbox socket; a Claude
    /// session of the same account sees it in `ListAgents` under the
    /// agent's own name and its `SendMessage` to that name goes straight
    /// into the agent's inbox.  That socket is the agent's, not the
    /// library's, so nothing between can filter it
    ViaHost,
}

/// What a hosted session's agent may do through the host's control
/// socket (`MARSPOT_CONTROL`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Control {
    /// list, start and stop its helpers, and send
    #[default]
    Full,
    /// a socket that answers reads only; a send or a helper start or
    /// stop is refused
    ReadOnly,
    /// `MARSPOT_CONTROL` says control is disabled: `marspot-peer` in the
    /// session refuses every control call and never falls back to the
    /// app's socket.  A process that removes the variable itself, or
    /// connects to a socket by path, is not stopped: like the rest of
    /// this, it guards against mistakes, not against a process of the
    /// same user that means to get around it
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PromptKind {
    RunCommand,
    EditFile,
    Fetch,
    Question,
    PlanConfirm,
    Startup,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Prompt {
    pub id: PromptId,
    pub kind: PromptKind,
    /// what the dialog shows; empty when it was not read
    pub detail: String,
    /// the agent's own wording and order; empty when not read
    pub options: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// a screen the adapter cannot read
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Busy,
    AwaitingInput,
    AwaitingApproval(Prompt),
    /// the agent exited on purpose; a resident session is restored
    Dormant,
    NeedsDesk(Reason),
    Gone,
}

/// How a session came back when the host opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Restore {
    /// its L3 was still running: the same process, the turn unbroken
    Reattached,
    /// its L3 was gone: a new one under the same number, the agent
    /// resumed by its conversation id
    Resumed,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSpec {
    pub name: SessionName,
    pub agent: Agent,
    /// never swapped for another model
    pub model: Option<String>,
    pub account: AccountChoice,
    pub cwd: PathBuf,
    /// launch flags from the allowlist only; replayed on every restore.
    /// `--settings` may carry hooks only.  The state the host is told
    /// is read from the agent's transcript and needs no tool, but a
    /// `--tools` list decides what the agent can do: a helper needs a
    /// tool that writes files (Write, Edit or Bash) to leave its result,
    /// messaging peers needs SendMessage and ListAgents, and marspot's
    /// MCP tools need the MCP tools left in.
    ///
    /// The hooks a host passes run with the agent's rights and can
    /// decide permission: a `PreToolUse` hook answering
    /// `permissionDecision: allow`, or a `PermissionRequest` hook, lets a
    /// tool call through that the class would have asked about.  The
    /// class caps what the agent may do only as far as the host's hooks
    /// leave it.  marspot's own hook is added once: an entry of the
    /// host's, or of the account's settings when they are read, that
    /// already runs `marspot-peer claude-hook` is not doubled.  Paths in
    /// `--settings` and `--mcp-config` are made absolute when the session
    /// starts, against the host's working directory then, and read again
    /// on every restore
    pub args: Vec<String>,
    pub class: Class,
    /// restored after a host or machine restart
    pub resident: bool,
    /// `true` (what a host should pass unless it builds its own tool
    /// set): marspot's MCP server joins the session's MCP config;
    /// `false`: only marspot's hooks are merged into its settings
    pub marspot_mcp: bool,
    pub inbound: Inbound,
    pub control: Control,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: SessionId,
    pub name: SessionName,
    pub agent: Agent,
    pub model: Option<String>,
    pub account: Option<u8>,
    pub class: Class,
    pub state: State,
    pub resident: bool,
    /// the Claude session uuid
    pub conversation: Option<String>,
    pub cwd: PathBuf,
    pub started_at: SystemTime,
    /// the agent's own transcript file, once it exists
    pub transcript: Option<PathBuf>,
}

/// What the host is told, in the order it happened per session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// `tag`: of the `say()` this state follows
    SessionState { s: SessionId, state: State, tag: Option<String> },
    SessionRestored { s: SessionId, how: Restore },
    /// a message waits in the host's inbox (`Embed::inbox_read`) under
    /// `id`: one to the host, or with `to` one sent from outside to a
    /// session or helper whose inbound goes through the host
    Inbox { id: crate::host_inbox::InboxId, to: Option<SessionId> },
    HelperState { h: HelperId, state: HelperState, tag: Option<String> },
    /// `result`: the whole of `result.md`, at most 256 KiB
    HelperEnded { h: HelperId, why: EndWhy, result: Option<String>, last_screen: String, tag: Option<String> },
    /// a session's L3 moved to another build; the agent kept running
    SwappedImage { s: SessionId, build: String },
    /// the ring overflowed: rebuild from `sessions()`
    Lagged,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_take_the_peerbus_shape_only() {
        assert!(HostName::new("host-1").is_ok());
        assert!(HostName::new("").is_err());
        assert!(HostName::new("Host").is_err());
        assert!(SessionName::new("a.b").is_err());
        assert!(SessionName::new(&"x".repeat(33)).is_err());
    }
}

