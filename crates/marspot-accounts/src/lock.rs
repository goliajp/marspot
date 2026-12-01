//! The two locks of the directory: `pick.lock`, waited for at most five
//! seconds, and `usage/poll.lock`, never waited for.

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::{Dir, Error};

/// How long a pick waits for another process's pick.
pub const PICK_WAIT: Duration = Duration::from_secs(5);

/// How often a waiting pick tries the lock again: a pick holds it for
/// a few file reads and one write.
const RETRY: Duration = Duration::from_millis(5);

/// An exclusive `flock`, held until dropped (closing the file releases it).
#[derive(Debug)]
pub struct FileLock {
    _file: File,
}

fn open(path: &Path) -> io::Result<File> {
    let f = crate::dir::file_options().read(true).write(true).create(true).truncate(false).open(path)?;
    crate::dir::tighten_file(&f)?;
    Ok(f)
}

/// One non-blocking attempt; false when another holder has it.
fn try_flock(file: &File) -> io::Result<bool> {
    if unsafe { marspot_sys::flock(file.as_raw_fd(), marspot_sys::LOCK_EX | marspot_sys::LOCK_NB) } == 0 {
        return Ok(true);
    }
    let e = io::Error::last_os_error();
    if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::Interrupted {
        Ok(false)
    } else {
        Err(e)
    }
}

impl FileLock {
    /// `pick.lock`, waiting at most `PICK_WAIT`.
    pub fn pick(dir: &Dir) -> Result<FileLock, Error> {
        Self::wait(&dir.pick_lock(), PICK_WAIT)
    }

    /// The lock at `path`, waiting at most `limit`.
    pub fn wait(path: &Path, limit: Duration) -> Result<FileLock, Error> {
        let file = open(path)?;
        let start = Instant::now();
        loop {
            if try_flock(&file)? {
                return Ok(FileLock { _file: file });
            }
            if start.elapsed() >= limit {
                return Err(Error::LockTimeout { waited: start.elapsed() });
            }
            std::thread::sleep(RETRY);
        }
    }

    /// `usage/poll.lock` when no other process polls; `None` when one
    /// does: read what it writes instead.
    pub fn poll(dir: &Dir) -> io::Result<Option<FileLock>> {
        let file = open(&dir.poll_lock())?;
        Ok(try_flock(&file)?.then_some(FileLock { _file: file }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> Dir {
        let d = Dir::at(std::env::temp_dir().join(format!("marspot-accounts-lock-{name}-{}", std::process::id())));
        d.create().unwrap();
        d
    }

    #[test]
    fn a_second_pick_waits_its_limit_and_gives_up() {
        let d = dir("pick");
        let held = FileLock::pick(&d).unwrap();
        let t = Instant::now();
        let second = FileLock::wait(&d.pick_lock(), Duration::from_millis(60));
        assert!(matches!(second, Err(Error::LockTimeout { .. })));
        assert!(t.elapsed() >= Duration::from_millis(60));
        drop(held);
        assert!(FileLock::pick(&d).is_ok());
        let _ = std::fs::remove_dir_all(d.root());
    }

    #[test]
    fn the_poll_lock_is_never_waited_for() {
        let d = dir("poll");
        let first = FileLock::poll(&d).unwrap();
        assert!(first.is_some());
        assert!(FileLock::poll(&d).unwrap().is_none());
        drop(first);
        assert!(FileLock::poll(&d).unwrap().is_some());
        let _ = std::fs::remove_dir_all(d.root());
    }
}
