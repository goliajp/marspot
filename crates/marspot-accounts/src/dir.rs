//! Where the shared directory is, and the paths inside it.

use std::fs::{DirBuilder, File, OpenOptions};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// The mode of the directories this crate makes: the leases and readings
/// say which accounts the person has and how much of each is used.
pub const DIR_MODE: u32 = 0o700;

/// The mode of every file this crate writes.
pub const FILE_MODE: u32 = 0o600;

/// Whether this process has told of a directory it could not close to
/// others; a pick makes the directory each time, and once is enough.
static WARNED_OPEN: AtomicBool = AtomicBool::new(false);

/// Same, for a directory that is a symlink and so is not chmod'ed.
static WARNED_LINK: AtomicBool = AtomicBool::new(false);

/// Same, for a chmod the filesystem refused.
static WARNED_CHMOD: AtomicBool = AtomicBool::new(false);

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

    /// Create the directory and the ones inside it, `DIR_MODE` each.  One
    /// that already exists (made by an older build, or under another
    /// umask) is set to `DIR_MODE` when this user owns it; one owned by
    /// another user is left as it is and a warning is told.
    pub fn create(&self) -> io::Result<()> {
        let mut b = DirBuilder::new();
        b.recursive(true).mode(DIR_MODE);
        b.create(&self.root)?;
        tighten_dir(&self.root)?;
        for sub in ["leases", "usage", "facts"] {
            let p = self.root.join(sub);
            b.create(&p)?;
            tighten_dir(&p)?;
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

/// Owned by the user this process acts as: the effective uid is the one
/// a chmod is checked against.
fn ours(md: &std::fs::Metadata) -> bool {
    md.uid() == unsafe { marspot_sys::geteuid() }
}

fn warn_once(once: &AtomicBool, tag: &str, detail: &str) {
    if !once.swap(true, Ordering::Relaxed) {
        crate::warn::warn(tag, detail);
    }
}

/// Set a directory of ours to `DIR_MODE`.  A symlink is never followed:
/// an override pointing at a link to, say, the home directory must not
/// close that directory.  One another user owns keeps its mode and is
/// told of once when others can reach it.  A chmod the filesystem
/// refuses (SMB, NFS, exFAT) is told of once and does not fail the
/// caller: the mode hardens the directory, which works without it.
pub(crate) fn tighten_dir(p: &Path) -> io::Result<()> {
    let md = std::fs::symlink_metadata(p)?;
    if md.file_type().is_symlink() {
        warn_once(&WARNED_LINK, "dir_link", &format!("{} is a symlink, its mode is left as it is", p.display()));
        return Ok(());
    }
    let mode = md.permissions().mode() & 0o777;
    if mode == DIR_MODE {
        return Ok(());
    }
    if !ours(&md) {
        if open_to_others(mode) {
            warn_once(&WARNED_OPEN, "dir_open", &format!("{} has mode {mode:o} and another owner, others can read the leases", p.display()));
        }
        return Ok(());
    }
    // chmod through a descriptor that cannot be a link, so a swap after
    // the check above cannot redirect it
    let set = OpenOptions::new()
        .read(true)
        .custom_flags(marspot_sys::O_DIRECTORY | marspot_sys::O_NOFOLLOW)
        .open(p)
        .and_then(|f| {
            let md = f.metadata()?;
            if ours(&md) && md.permissions().mode() & 0o777 != DIR_MODE {
                f.set_permissions(std::fs::Permissions::from_mode(DIR_MODE))?;
            }
            Ok(())
        });
    if let Err(e) = set {
        warn_once(&WARNED_CHMOD, "chmod", &format!("{} stays mode {mode:o}: {e}", p.display()));
    }
    Ok(())
}

/// Set an opened file of ours to `FILE_MODE`: `OpenOptions::mode` only
/// applies when the open creates the file.  A refused chmod is told of
/// once and does not fail the open, as for directories.
pub(crate) fn tighten_file(f: &File) -> io::Result<()> {
    let md = f.metadata()?;
    let mode = md.permissions().mode() & 0o777;
    if mode != FILE_MODE
        && ours(&md)
        && let Err(e) = f.set_permissions(std::fs::Permissions::from_mode(FILE_MODE))
    {
        warn_once(&WARNED_CHMOD, "chmod", &format!("a file stays mode {mode:o}: {e}"));
    }
    Ok(())
}

/// Open options for a file of the directory: `FILE_MODE` when created,
/// and a symlink in the file's place is refused, not followed.
pub(crate) fn file_options() -> OpenOptions {
    let mut o = OpenOptions::new();
    o.mode(FILE_MODE).custom_flags(marspot_sys::O_NOFOLLOW);
    o
}

#[cfg(test)]
#[path = "dir_tests.rs"]
mod tests;
