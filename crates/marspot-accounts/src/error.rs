//! What a pick or a lease operation can fail with.

use std::fmt;
use std::time::Duration;

use crate::{AccountReading, Agent};

#[derive(Debug)]
pub enum Error {
    /// No account the readings cover takes this model now.  Each
    /// account's readings for it say why and when it comes back.
    NoAccount { agent: Agent, model: Option<String>, per_account: Vec<AccountReading> },
    /// A file in the directory was written by a newer marspot than this
    /// one reads: nothing is picked rather than guessed.
    Version { what: &'static str, ours: (u32, u32), theirs: u32 },
    /// Another process held `pick.lock` the whole time we waited.
    LockTimeout { waited: Duration },
    Io(std::io::Error),
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NoAccount { agent, model, per_account } => {
                write!(f, "no {} account takes {} now", agent.word(), model.as_deref().unwrap_or("its default model"))?;
                for a in per_account {
                    write!(f, "; {}", a.summary())?;
                }
                Ok(())
            }
            Error::Version { what, ours, theirs } => {
                write!(f, "{what} version {theirs} is newer than this build reads ({}..={}); update this side", ours.0, ours.1)
            }
            Error::LockTimeout { waited } => {
                write!(f, "another process held the accounts pick lock for {} ms; try again", waited.as_millis())
            }
            Error::Io(e) => write!(f, "accounts directory: {e}"),
        }
    }
}

impl std::error::Error for Error {}
