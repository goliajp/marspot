//! The accounts directory every marspot process on this machine shares.
//!
//! No process sits in the middle: the app and any number of hosts agree
//! through files and one lock, so whichever of them runs, alone or
//! together, picks the same way.
//!
//! The directory is `~/Library/Application Support/marspot-accounts`, or
//! `MARSPOT_ACCOUNTS_DIR` when set.  Whichever process first needs it
//! makes it (`Dir::create`): the app on its first allocation scan, lease
//! write or pick, and a host when the embed library opens.  The
//! directories are made mode 0700 and every file this crate writes is
//! 0600, since the leases and readings say which accounts
//! the person has and how much of each is used.  A directory, lock file
//! or day's facts log that already exists with another mode (an older
//! build, another umask) is set to 0700 or 0600 when this user owns it;
//! a directory another user owns keeps its mode, and when group or
//! others can reach it a warning goes to the process's log.
//!
//! Layout:
//!
//! - `pick.lock`: an account is picked under an exclusive `flock` on it,
//!   waited for at most five seconds.
//! - `leases/*.lease`: one file per placement, written to a temporary
//!   name opened with `O_EXCL` and renamed into place.  A lease whose
//!   holder process is gone (pid and start time, the rule peerbus judges
//!   a session record by) counts for nothing, and the next holder of
//!   the lock removes it.
//! - `usage/<agent>.json`: each account's latest readings; one process
//!   polls (`usage/poll.lock`, never waited for), the others read what
//!   it wrote.  A reading over fifteen minutes old is stale, and a stale
//!   account is not picked.
//! - `facts/<agent>-<day>.log`: placements and refusals, appended per
//!   day under the caps of a day's log.
//! - `hosts.toml`: the highest permission class each host may run at;
//!   written by the host's side, never by marspot, only read here.
//!
//! Leases and readings are derivations, rebuilt from the sessions that
//! hold them and the next poll; the facts are only ever appended.

mod dir;
mod error;
pub mod facts;
pub mod hosts;
pub mod lease;
mod live;
mod lock;
pub mod pick;
pub mod scene;
pub mod usage;
mod warn;

pub use dir::{Dir, ENV_DIR};
pub use error::Error;
pub use hosts::{Class, cap_for};
pub use lease::{Holder, Lease};
pub use live::{alive, lstart};
pub use lock::FileLock;
pub use pick::{Choice, Spec, held_of, pick_account, pick_locked, placed_of, rehold, release, release_session, replace, sessions_of};
pub use scene::{AccountReading, WindowReading};
pub use warn::{Sink, set_warn};

/// The agents whose accounts are chosen by their usage.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Agent {
    Claude,
    Codex,
    Kimi,
}

impl Agent {
    /// The word files carry for it.
    pub fn word(self) -> &'static str {
        match self {
            Agent::Claude => "claude",
            Agent::Codex => "codex",
            Agent::Kimi => "kimi",
        }
    }

    pub fn from_word(w: &str) -> Option<Agent> {
        match w {
            "claude" => Some(Agent::Claude),
            "codex" => Some(Agent::Codex),
            "kimi" => Some(Agent::Kimi),
            _ => None,
        }
    }
}

/// The model class a lease holds an account for: the restricted model
/// (Fable) or any other.
pub use marspot_agent::quota::Class as ModelClass;

/// Unix seconds now.
pub fn unix_now() -> i64 {
    marspot_agent::quota::unix_now()
}
