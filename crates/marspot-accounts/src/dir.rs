//! Where the shared directory is, and the paths inside it.

use std::io;
use std::path::{Path, PathBuf};

/// Overrides the directory: a sandbox and every test use their own, so
/// nothing but the processes the person runs ever touches the real one.
pub const ENV_DIR: &str = "MARSPOT_ACCOUNTS_DIR";

/// The shared accounts directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dir {
    root: PathBuf,
}

impl Dir {
    /// `MARSPOT_ACCOUNTS_DIR` when set and not empty, else
    /// `~/Library/Application Support/marspot-accounts`.  `None` with
    /// neither that variable nor `HOME`.
    pub fn from_env() -> Option<Dir> {
        if let Some(d) = std::env::var_os(ENV_DIR).filter(|d| !d.is_empty()) {
            return Some(Dir::at(PathBuf::from(d)));
        }
        let home = std::env::var_os("HOME").filter(|h| !h.is_empty())?;
        Some(Dir::at(PathBuf::from(home).join("Library/Application Support/marspot-accounts")))
    }

    pub fn at(root: PathBuf) -> Dir {
        Dir { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Create the directory and the ones inside it.
    pub fn create(&self) -> io::Result<()> {
        for sub in ["leases", "usage", "facts"] {
            std::fs::create_dir_all(self.root.join(sub))?;
        }
        Ok(())
    }

    pub fn pick_lock(&self) -> PathBuf {
        self.root.join("pick.lock")
    }

    pub fn leases(&self) -> PathBuf {
        self.root.join("leases")
    }

    pub fn usage(&self, agent: crate::Agent) -> PathBuf {
        self.root.join("usage").join(format!("{}.json", agent.word()))
    }

    pub fn poll_lock(&self) -> PathBuf {
        self.root.join("usage/poll.lock")
    }

    pub fn facts(&self) -> PathBuf {
        self.root.join("facts")
    }

    pub fn hosts(&self) -> PathBuf {
        self.root.join("hosts.toml")
    }
}
