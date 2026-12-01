//! What a call can fail with.  Each says who, in what condition, and
//! what the host can do; nothing is retried or swallowed inside.

use std::fmt;

use crate::AccountReading;
use crate::types::{Agent, Class, SessionId};

#[derive(Debug)]
pub enum Error {
    /// another `Embed` holds this state root
    Busy { holder_pid: i32 },
    /// no account can take this agent and model now; each account's
    /// readings of it, with when it takes the model again
    NoAccount { agent: Agent, model: Option<String>, per_account: Vec<AccountReading> },
    /// refused before anything was started
    Refused { why: Refusal },
    NotFound { what: &'static str, id: String },
    Version { what: &'static str, ours: (u32, u32), theirs: u32 },
    /// the agent exited and is not being restored
    AgentGone { s: SessionId },
    /// a name not of the shape `[a-z0-9-]{1,32}`
    BadName { what: &'static str, name: String },
    Io(std::io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapSource {
    HostsToml,
    Parent(SessionId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitKind {
    Sessions,
    Helpers,
    Queue,
    SayBacklog,
    /// bytes of one `say`
    MessageBytes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    ClassAboveCap { asked: Class, cap: Class, from: CapSource },
    NameTaken { name: String },
    Limit { which: LimitKind, cap: u32 },
    NotIdle { s: SessionId },
    PromptChanged { s: SessionId },
    Unsupported { agent: Agent, op: &'static str },
    FlagNotAllowed { flag: String },
    /// a `--settings` key other than `hooks`
    SettingNotAllowed { key: String },
    /// a `--settings` or `--mcp-config` value that does not read, or
    /// does not have the shape the flag takes
    LaunchFile { flag: String, value: String, why: String },
    /// no `marspot-peer` to run marspot's hooks: the session's messages
    /// by pane name and its tools would not work
    NoPeer,
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Busy { holder_pid } => {
                write!(f, "the state root is open in process {holder_pid}; close it there or use another state root")
            }
            Error::NoAccount { agent, model, per_account } => {
                write!(f, "no {agent:?} account can take model {} now", model.as_deref().unwrap_or("(default)"))?;
                for a in per_account {
                    write!(f, "; {}", a.summary())?;
                }
                Ok(())
            }
            Error::Refused { why } => write!(f, "refused, nothing was started: {why}"),
            Error::NotFound { what, id } => write!(f, "no {what} {id}"),
            Error::Version { what, ours, theirs } => {
                write!(f, "{what} speaks version {theirs}, this library reads {} to {}", ours.0, ours.1)
            }
            Error::AgentGone { s } => write!(f, "the agent of session {} exited and is not being restored", s.0),
            Error::BadName { what, name } => write!(f, "{what} {name:?} is not 1 to 32 of a-z, 0-9 and -"),
            Error::Io(e) => write!(f, "{e}"),
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::ClassAboveCap { asked, cap, from } => {
                let from = match from {
                    CapSource::HostsToml => "the host's cap in hosts.toml".to_string(),
                    CapSource::Parent(s) => format!("its parent session {}", s.0),
                };
                write!(f, "class {asked:?} is above {cap:?}, the cap set by {from}")
            }
            Refusal::NameTaken { name } => write!(f, "a session named {name} is already hosted"),
            Refusal::Limit { which, cap } => write!(f, "{which:?} is at its limit of {cap}"),
            Refusal::NotIdle { s } => write!(f, "session {} is not waiting for input", s.0),
            Refusal::PromptChanged { s } => write!(f, "the prompt of session {} is no longer on its screen", s.0),
            Refusal::Unsupported { agent, op } => write!(f, "{op} is not supported for {agent:?} sessions yet"),
            Refusal::FlagNotAllowed { flag } => {
                write!(f, "launch flag {flag} is not allowed: only the carried flags pass, and the class sets permission")
            }
            Refusal::SettingNotAllowed { key } => {
                write!(f, "settings key {key} is not allowed: --settings may carry hooks only, and the class sets permission")
            }
            Refusal::LaunchFile { flag, value, why } => write!(f, "{flag} {value}: {why}"),
            Refusal::NoPeer => write!(
                f,
                "marspot-peer was not found (MARSPOT_PEER_BIN, beside this program, or ~/.local/bin): the session would run without marspot's hooks"
            ),
        }
    }
}

impl std::error::Error for Error {}
