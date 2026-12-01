//! Where a session's account and the host's permission cap come from:
//! the accounts directory every marspot process on the machine shares.
//!
//! A start picks under the directory's lock by the same placement the
//! app's leases are counted by, and writes a lease held by the host
//! (`embed:<host>`) for as long as the session's process is not up;
//! once it is, the lease is handed to that process, so a host that
//! closes or dies keeps the account held while the session runs.
//! `end`, and a session whose process exits for good, give it back.
//! `hosts.toml` there sets the host's cap.

use std::path::PathBuf;

use marspot_accounts as acc;

use crate::error::Error;
use crate::meta::Meta;
use crate::types::{AccountChoice, Agent, Class, HostName, SessionId};

/// What a placement is asked for.
pub(crate) struct PickSpec<'a> {
    pub agent: Agent,
    pub model: Option<&'a str>,
    pub account: AccountChoice,
    pub session: SessionId,
}

/// One placement: the account a session runs under, and its lease,
/// held by this process until handed to the session's.
#[derive(Clone, Debug)]
pub(crate) struct Placed {
    pub profile: u8,
    /// the agent's configuration directory for that account
    pub config_dir: PathBuf,
    pub lease: acc::Lease,
}

pub(crate) struct Shared {
    dir: acc::Dir,
    home: PathBuf,
    holder: acc::Holder,
}

fn agent_of(a: Agent) -> acc::Agent {
    match a {
        Agent::Claude => acc::Agent::Claude,
        Agent::Codex => acc::Agent::Codex,
    }
}

fn agent_from(a: acc::Agent) -> Agent {
    match a {
        acc::Agent::Codex => Agent::Codex,
        _ => Agent::Claude,
    }
}

pub(crate) fn error_of(e: acc::Error) -> Error {
    match e {
        acc::Error::NoAccount { agent, model, per_account } => Error::NoAccount { agent: agent_from(agent), model, per_account },
        acc::Error::Version { what, ours, theirs } => Error::Version { what, ours, theirs },
        acc::Error::LockTimeout { .. } => Error::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, e.to_string())),
        acc::Error::Io(e) => Error::Io(e),
    }
}

impl Shared {
    /// The directory at `root`, or the shared default; made now.
    pub(crate) fn open(root: Option<PathBuf>, host: &HostName) -> Result<Shared, Error> {
        let missing = |what: &str| Error::Io(std::io::Error::new(std::io::ErrorKind::NotFound, format!("no {what}: HOME is not set")));
        let dir = match root {
            Some(r) => acc::Dir::at(r),
            None => acc::Dir::from_env().ok_or_else(|| missing("accounts directory"))?,
        };
        dir.create()?;
        let home = std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from).ok_or_else(|| missing("home"))?;
        Ok(Shared { dir, home, holder: acc::Holder::Embed(host.as_str().to_string()) })
    }

    /// The configuration directory of Claude account `n`: 0 is the
    /// default home.
    pub(crate) fn config_dir(&self, n: u8) -> PathBuf {
        if n == 0 { self.home.join(".claude") } else { self.home.join(format!(".claude-profile-{n}")) }
    }

    fn spec(&self, agent: Agent, model: Option<&str>, choice: acc::Choice, session: SessionId, pid: i32) -> acc::Spec {
        acc::Spec {
            agent: agent_of(agent),
            model: model.map(str::to_string),
            choice,
            class: None,
            holder: self.holder.clone(),
            pid,
            session: session.0,
            until: None,
            among: None,
        }
    }

    /// Pick an account for a session about to start, leased to this
    /// process meanwhile.
    pub(crate) fn pick(&self, s: &PickSpec<'_>) -> Result<Placed, Error> {
        if s.agent != Agent::Claude {
            return Err(Error::Refused { why: crate::error::Refusal::Unsupported { agent: s.agent, op: "a hosted session" } });
        }
        let choice = match s.account {
            AccountChoice::Auto => acc::Choice::Auto,
            AccountChoice::Profile(n) => acc::Choice::Profile(n),
        };
        let spec = self.spec(s.agent, s.model, choice, s.session, std::process::id() as i32);
        let lease = acc::pick_account(&self.dir, &spec).map_err(error_of)?;
        Ok(Placed { profile: lease.profile, config_dir: self.config_dir(lease.profile), lease })
    }

    /// Hand the lease to the session's process, `pid`.
    pub(crate) fn hand_to(&self, p: &Placed, pid: i32) -> Result<(), Error> {
        acc::rehold(&self.dir, &p.lease, pid).map(drop).map_err(error_of)
    }

    /// The lease of a session running (or resumed) in process `pid` on
    /// its recorded account, written when none counts.  A session with
    /// no recorded account holds none.
    pub(crate) fn keep(&self, meta: &Meta, pid: i32) -> Result<(), Error> {
        let Some(n) = meta.profile else { return Ok(()) };
        let lock = acc::FileLock::pick(&self.dir).map_err(error_of)?;
        let now = acc::unix_now();
        let leases = acc::lease::sweep(&self.dir, now, &lock).map_err(error_of)?;
        let mine = |l: &&acc::Lease| l.holder == self.holder && l.session == meta.id.0;
        if leases.iter().filter(mine).any(|l| l.pid == pid) {
            return Ok(());
        }
        for l in leases.iter().filter(mine) {
            acc::lease::remove(&self.dir, &l.name)?;
        }
        let spec = self.spec(meta.agent, meta.model.as_deref(), acc::Choice::Keep(n), meta.id, pid);
        acc::pick_locked(&self.dir, &spec, &leases, now, &lock).map(drop).map_err(error_of)
    }

    /// The session ended: its leases go.
    pub(crate) fn release(&self, session: SessionId) -> Result<(), Error> {
        acc::release_session(&self.dir, &self.holder, session.0).map(drop).map_err(error_of)
    }

    /// The highest class `host` may run sessions in.
    pub(crate) fn cap_for(&self, host: &HostName) -> Class {
        match acc::cap_for(&self.dir, host.as_str()) {
            acc::Class::Bypass => Class::Bypass,
            acc::Class::Prompting => Class::Prompting,
        }
    }

    /// Each account of `agent` as the readings and leases have it now.
    pub(crate) fn readings(&self, agent: Agent) -> Result<Vec<acc::AccountReading>, Error> {
        let now = acc::unix_now();
        let Some(r) = acc::usage::read(&self.dir, agent_of(agent)).map_err(error_of)? else { return Ok(Vec::new()) };
        let leases = acc::lease::live(&self.dir, now).map_err(error_of)?;
        Ok(acc::scene::readings_of(&r, &leases, None, now))
    }
}
