//! `fsync(2)` for files and directories.
//!
//! std's `sync_all` and `sync_data` are `fcntl(F_FULLFSYNC)` on macOS:
//! a flush of the drive's whole cache that waits behind every other
//! writer on the machine, tens of milliseconds on a busy one.  `fsync`
//! hands what was written to the drive, so it outlives the process and
//! the kernel; a power cut may still lose what sits in the drive's
//! cache.  Files that must come back whole after a power cut keep
//! `sync_all`.
//!
//! `F_BARRIERFSYNC` would also keep the order of writes across a power
//! cut; nothing written through here promises more than a kernel crash
//! needs, and every reader already handles a file or name that is
//! missing.

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::path::Path;

/// What was written to `f`, handed to the drive.
pub fn file(f: &File) -> io::Result<()> {
    loop {
        // SAFETY: a descriptor `f` owns and keeps open
        if unsafe { marspot_sys::fsync(f.as_raw_fd()) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// The entries of `dir` (names created, renamed or removed in it),
/// handed to the drive: a renamed file is found under its new name
/// only once its directory is synced.
pub fn dir(dir: &Path) -> io::Result<()> {
    file(&File::open(dir)?)
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    #[test]
    fn syncs_a_file_and_its_directory() {
        let d = std::env::temp_dir().join(format!("to-drive-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let mut f = std::fs::File::create(d.join("a")).unwrap();
        f.write_all(b"x").unwrap();
        super::file(&f).unwrap();
        super::dir(&d).unwrap();
        assert!(super::dir(&d.join("missing")).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
