//! Where the shared directory is, and the paths inside it.

use std::fs::{DirBuilder, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// The mode of the directories this crate makes: the leases and readings
/// say which accounts the person has and how much of each is used.
pub const DIR_MODE: u32 = 0o700;

/// The mode of every file this crate writes.
pub const FILE_MODE: u32 = 0o600;

/// Whether this process has told of a root others can read; a pick
/// makes the directory each time, and once is enough to say it.
static WARNED_OPEN: AtomicBool = AtomicBool::new(false);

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

    /// Create the directory and the ones inside it, `DIR_MODE` each.  A
    /// root that already exists is left as it is, since another process
    /// may own it; when group or others can reach it a warning is told.
    pub fn create(&self) -> io::Result<()> {
        let existed = self.root.is_dir();
        let mut b = DirBuilder::new();
        b.recursive(true).mode(DIR_MODE);
        b.create(&self.root)?;
        for sub in ["leases", "usage", "facts"] {
            b.create(self.root.join(sub))?;
        }
        if existed {
            let mode = std::fs::metadata(&self.root)?.permissions().mode() & 0o777;
            if open_to_others(mode) && !WARNED_OPEN.swap(true, Ordering::Relaxed) {
                crate::warn::warn("dir_open", &format!("{} has mode {mode:o}, others can read the leases", self.root.display()));
            }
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

/// Whether a directory of `mode` lets group or others in.
pub(crate) fn open_to_others(mode: u32) -> bool {
    mode & 0o077 != 0
}

/// Open options for a file of the directory: `FILE_MODE` when created.
pub(crate) fn file_options() -> OpenOptions {
    let mut o = OpenOptions::new();
    o.mode(FILE_MODE);
    o
}

#[cfg(test)]
#[path = "dir_tests.rs"]
mod tests;
