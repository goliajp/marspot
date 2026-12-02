//! The host's own state root: where its lock, owner record, sessions
//! and their records are.  Never the app's root; every path is derived
//! from the root the host named, never from this process's environment.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use crate::error::Error;

#[derive(Clone, Debug)]
pub(crate) struct Root(PathBuf);

impl Root {
    pub(crate) fn new(path: PathBuf) -> io::Result<Root> {
        std::fs::create_dir_all(path.join("sessions"))?;
        std::fs::create_dir_all(path.join("embed/sessions"))?;
        Ok(Root(path))
    }
    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
    pub(crate) fn session_dir(&self, id: u64) -> PathBuf {
        self.0.join("sessions").join(id.to_string())
    }
    pub(crate) fn entry(&self, id: u64) -> PathBuf {
        self.session_dir(id).join("entry.toml")
    }
    /// What the host knows of session `id`: kept apart from the L3's
    /// own directory, which the L3 removes when it is closed.
    pub(crate) fn record(&self, id: u64) -> PathBuf {
        self.0.join("embed/sessions").join(format!("{id}.json"))
    }
    pub(crate) fn records_dir(&self) -> PathBuf {
        self.0.join("embed/sessions")
    }
    /// The settings and MCP files written for session `id`'s launch.
    pub(crate) fn launch_dir(&self, id: u64) -> PathBuf {
        self.0.join("embed/launch").join(id.to_string())
    }
    pub(crate) fn helper_dir(&self, id: u64) -> PathBuf {
        self.0.join("helpers").join(id.to_string())
    }
    pub(crate) fn owner(&self) -> PathBuf {
        self.0.join("owner")
    }
    pub(crate) fn events_log(&self) -> PathBuf {
        self.0.join("events.log")
    }
    /// The image a session moves to on an update: the session reads
    /// `binaries/current/` of its own root, so the host links it to
    /// the binary it follows.
    pub(crate) fn current_session_bin(&self) -> PathBuf {
        self.0.join("binaries/current/marspot-session")
    }
}

/// `host.lock`, held for as long as the `Embed` is open.
pub(crate) fn lock(root: &Root) -> Result<File, Error> {
    let mut f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(root.path().join("host.lock"))?;
    // SAFETY: flock on a descriptor this function owns.
    if unsafe { marspot_sys::flock(f.as_raw_fd(), marspot_sys::LOCK_EX | marspot_sys::LOCK_NB) } != 0 {
        let mut text = String::new();
        f.read_to_string(&mut text)?;
        return Err(Error::Busy { holder_pid: text.trim().parse().unwrap_or(0) });
    }
    f.set_len(0)?;
    f.seek(SeekFrom::Start(0))?;
    f.write_all(format!("{}\n", std::process::id()).as_bytes())?;
    set_cloexec(&f);
    Ok(f)
}

fn set_cloexec(f: &File) {
    // SAFETY: a flag change on a descriptor this process owns.
    unsafe { marspot_sys::fcntl(f.as_raw_fd(), marspot_sys::F_SETFD, marspot_sys::FD_CLOEXEC) };
}

/// Write the owner record naming this process as the host the root's
/// sessions wait for.  Written on open and again whenever this
/// process's executable is renamed or replaced: the record is judged by
/// the path the running process reports.
pub(crate) fn write_owner(root: &Root) -> io::Result<()> {
    let pid = std::process::id() as i32;
    let exe = marspot_term::platform::pid_exe_path(pid).map_or_else(std::env::current_exe, Ok)?;
    let record = marspot_term::owner::Record::embed(pid, &exe);
    let tmp = root.path().join(".owner.tmp");
    std::fs::write(&tmp, record.encode())?;
    std::fs::rename(&tmp, root.owner())
}

/// The next session number of this root, under the lock every
/// allocator of a state root takes, never below a number already on
/// disk.
pub(crate) fn allocate_id(root: &Root) -> io::Result<u64> {
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.path().join("sessions/.next_id"))?;
    // SAFETY: a blocking flock on a descriptor this function owns.
    if unsafe { marspot_sys::flock(f.as_raw_fd(), marspot_sys::LOCK_EX) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let mut text = String::new();
    f.read_to_string(&mut text)?;
    let floor = ids_on_disk(root).into_iter().max().unwrap_or(0);
    let id = text.trim().parse::<u64>().unwrap_or(0).max(floor) + 1;
    f.set_len(0)?;
    f.seek(SeekFrom::Start(0))?;
    f.write_all(id.to_string().as_bytes())?;
    marspot_term::to_drive::file(&f)?;
    Ok(id)
}

fn ids_on_disk(root: &Root) -> Vec<u64> {
    let mut out = Vec::new();
    for dir in [root.path().join("sessions"), root.records_dir()] {
        let Ok(rd) = std::fs::read_dir(dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if let Ok(id) = name.trim_end_matches(".json").parse::<u64>() {
                out.push(id);
            }
        }
    }
    out
}

/// Append one fact to `events.log`, turned over at 8 MiB.
pub(crate) fn log_fact(root: &Root, line: &str) -> io::Result<()> {
    const TURN_OVER: u64 = 8 << 20;
    let path = root.events_log();
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > TURN_OVER) {
        std::fs::rename(&path, root.path().join("events.log.1"))?;
    }
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let mut f = OpenOptions::new().create(true).append(true).open(path)?;
    f.write_all(format!("{secs}\t{line}\n").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root() -> Root {
        let dir = std::env::temp_dir().join(format!("embed-root-{}-{}", std::process::id(), marspot_peer::rand::hex(4)));
        Root::new(dir).unwrap()
    }

    #[test]
    fn a_second_lock_on_one_root_names_the_holder() {
        let r = root();
        let held = lock(&r).unwrap();
        match lock(&r) {
            Err(Error::Busy { holder_pid }) => assert_eq!(holder_pid, std::process::id() as i32),
            other => panic!("{other:?}"),
        }
        drop(held);
        assert!(lock(&r).is_ok());
        std::fs::remove_dir_all(r.path()).unwrap();
    }

    #[test]
    fn ids_never_fall_below_a_session_on_disk() {
        let r = root();
        assert_eq!(allocate_id(&r).unwrap(), 1);
        std::fs::create_dir_all(r.session_dir(40)).unwrap();
        assert_eq!(allocate_id(&r).unwrap(), 41);
        std::fs::remove_file(r.path().join("sessions/.next_id")).unwrap();
        assert_eq!(allocate_id(&r).unwrap(), 41);
        std::fs::remove_dir_all(r.path()).unwrap();
    }
}
