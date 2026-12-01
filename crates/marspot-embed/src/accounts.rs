//! Where a session's account and the host's permission cap come from.
//!
//! The shared account directory (leases under one lock, the usage
//! readings, `hosts.toml`) is its own crate; until it is linked here
//! [`Interim`] stands in: it hands out the profile asked for without a
//! lease, and caps every host at `Prompting`, which is what a host with
//! no line in `hosts.toml` gets.  The library calls only [`Accounts`],
//! so the shared crate replaces `Interim` in `Embed::open` and nowhere
//! else.

use std::path::PathBuf;

use crate::error::Error;
use crate::types::{AccountChoice, Agent, Class, HostName, SessionId};

/// What a placement is asked for.  The interim reads only the agent
/// and the account; the rest is what a lease records.
#[allow(dead_code)]
pub(crate) struct PickSpec<'a> {
    pub host: &'a HostName,
    pub agent: Agent,
    pub model: Option<&'a str>,
    pub class: Class,
    pub account: AccountChoice,
    pub session: SessionId,
    /// the process that holds the lease while the host is away
    pub holder_pid: i32,
}

/// One placement: the account a session runs under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Lease {
    pub profile: Option<u8>,
    /// the agent's configuration directory for that account
    pub config_dir: PathBuf,
}

pub(crate) trait Accounts: Send + Sync {
    fn pick_account(&self, spec: &PickSpec<'_>) -> Result<Lease, Error>;
    /// The highest class `host` may run sessions in.
    fn cap_for(&self, host: &HostName) -> Class;
    /// The session holding `lease` ended.
    fn release(&self, session: SessionId);
}

pub(crate) struct Interim;

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/tmp"), PathBuf::from)
}

impl Accounts for Interim {
    fn pick_account(&self, spec: &PickSpec<'_>) -> Result<Lease, Error> {
        if spec.agent != Agent::Claude {
            return Err(Error::Refused {
                why: crate::error::Refusal::Unsupported { agent: spec.agent, op: "a hosted session" },
            });
        }
        Ok(match spec.account {
            AccountChoice::Profile(n) => Lease { profile: Some(n), config_dir: home().join(format!(".claude-profile-{n}")) },
            AccountChoice::Auto => Lease { profile: None, config_dir: home().join(".claude") },
        })
    }

    fn cap_for(&self, _host: &HostName) -> Class {
        Class::Prompting
    }

    fn release(&self, _session: SessionId) {}
}
