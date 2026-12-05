//! Starting, finding and talking to a session's `marspot-session`
//! process: the same exec and handshake the app's core uses, under the
//! host's state root.

use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use marspot_term::launch::Child;
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use marspot_term::exec_contract::{ExecKind, sweep_env};
use marspot_term::grid_shm::{self, SessionRegions};
use marspot_term::session_registry::{SessionEntry, entry_is_live_with, parse_session_entry_text};
use marspot_term::shell_proto::{Frame, MsgType, encode_inject_input};

use crate::root::Root;

const COLS: u16 = 120;
const ROWS: u16 = 40;
const SHM_TARGET_FD: RawFd = 4;
/// What a booting session may take to register and answer: it may be
/// applying a large saved screen first.
const BOOT: Duration = Duration::from_secs(10);

pub(crate) struct Spawned {
    pub child: Child,
    pub control: UnixStream,
    pub entry: SessionEntry,
}

pub(crate) fn regions(root: &Root, id: u64) -> SessionRegions {
    SessionRegions::in_root(root.path(), id)
}

/// Start session `id`'s process from `bin`, in `cwd`, and attach.
pub(crate) fn spawn(root: &Root, bin: &Path, id: u64, cwd: &Path) -> io::Result<Spawned> {
    let regions = regions(root, id);
    let region = regions.create(COLS, ROWS)?;
    let raw = region.as_raw_fd();
    // SAFETY: a flag change on a descriptor this function owns.
    unsafe { marspot_sys::fcntl(raw, marspot_sys::F_SETFD, marspot_sys::FD_CLOEXEC) };
    let mut cmd = Command::new(on_path(bin));
    cmd.env("MARSPOT_STATE_DIR", root.path())
        .env(grid_shm::ENV_SHM_FD, SHM_TARGET_FD.to_string())
        .env("MARSPOT_SESSION_ID", id.to_string())
        .env("MARSPOT_SHM_NAME", regions.grid_name().to_string_lossy().as_ref())
        .env("MARSPOT_INITIAL_CWD", cwd)
        .env_remove("MARSPOT_SHADOW_OF")
        .env_remove("MARSPOT_SHADOW_IDLE_S");
    sweep_env(ExecKind::SessionSpawn, &mut cmd);
    // never a fork: a host has other threads.  The host's own stdio may
    // be a pipe its parent reads to the end, and a session that outlives
    // the host must not hold it open: /dev/null as 0-2, the frame region
    // as fd 4, nothing else of the host's
    let null = std::fs::File::open("/dev/null")?;
    let n = null.as_raw_fd();
    let fds = [(n, 0), (n, 1), (n, 2), (raw, SHM_TARGET_FD)];
    let mut child = marspot_term::launch::spawn(&cmd, &marspot_term::launch::Opts { fds: &fds, ..Default::default() })?;
    note_spawned(child.id() as i32);
    drop(region);
    match wait_registered(root, id, child.id() as i32).and_then(|e| Ok((connect(&e.socket, Instant::now() + BOOT)?, e))) {
        Ok((control, entry)) => Ok(Spawned { child, control, entry }),
        Err(e) => {
            let _ = child.kill();
            wait_child(child);
            Err(e)
        }
    }
}

/// `bin` as given, or found on `PATH` when it is a bare name (the
/// launcher makes no search of its own).
fn on_path(bin: &Path) -> std::path::PathBuf {
    if bin.components().count() > 1 {
        return bin.to_path_buf();
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).map(|d| d.join(bin)).find(|p| p.is_file()).unwrap_or_else(|| bin.to_path_buf())
}

/// The entry session `id`'s new process `pid` writes, once it has.
fn wait_registered(root: &Root, id: u64, pid: i32) -> io::Result<SessionEntry> {
    let deadline = Instant::now() + BOOT;
    loop {
        if let Some(e) = read_entry(root, id).filter(|e| e.pid == pid) {
            return Ok(e);
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(io::ErrorKind::TimedOut, format!("session {id} never registered")));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Connect and handshake, retrying the shapes a booting or updating
/// session shows until `deadline`.
fn connect(sock: &Path, deadline: Instant) -> io::Result<UnixStream> {
    loop {
        match marspot_term::uds_session_client::connect_with_handshake_by(sock, deadline) {
            Ok(s) => return Ok(s),
            Err(e) if Instant::now() >= deadline => return Err(e),
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

pub(crate) fn read_entry(root: &Root, id: u64) -> Option<SessionEntry> {
    parse_session_entry_text(&std::fs::read_to_string(root.entry(id)).ok()?).ok()
}

/// Session `id`'s process, when the entry names one that is running
/// now and is a session process that started before the entry was
/// written.
pub(crate) fn live_entry(root: &Root, id: u64) -> Option<SessionEntry> {
    let e = read_entry(root, id)?;
    let m = std::fs::metadata(root.entry(id)).ok()?;
    let written_us = (m.mtime() as u64).saturating_mul(1_000_000) + (m.mtime_nsec() as u64) / 1000;
    let start = marspot_term::platform::pid_start_us(e.pid)?;
    entry_is_live_with(&e, written_us, start).then_some(e)
}

/// Attach to a session process that is running.
pub(crate) fn attach(e: &SessionEntry) -> io::Result<UnixStream> {
    connect(&e.socket, Instant::now() + Duration::from_secs(5))
}

/// Bytes into the session's terminal, verbatim: only the launch command
/// goes this way, never a message to the agent.
pub(crate) fn type_bytes(mut s: &UnixStream, id: u64, bytes: &[u8]) -> io::Result<()> {
    Frame::new(MsgType::InjectInput, encode_inject_input(id, bytes)).write_to(&mut s).map(drop)
}

/// Ask the session to move to the image in its root's `current/`.
pub(crate) fn ask_update(mut s: &UnixStream) -> io::Result<()> {
    Frame::new(MsgType::SessionUpdate, Vec::new()).write_to(&mut s).map(drop)
}

/// The session processes this process started and has not collected:
/// only these are ever reaped by pid, so a pid an entry names that was
/// reused by another child of the host is never taken from it.  Bounded
/// by the sessions started; each leaves when collected.
static SPAWNED: Mutex<Vec<i32>> = Mutex::new(Vec::new());

fn spawned() -> std::sync::MutexGuard<'static, Vec<i32>> {
    SPAWNED.lock().unwrap_or_else(|e| e.into_inner())
}

fn note_spawned(pid: i32) {
    spawned().push(pid);
}

fn collected(pid: i32) {
    spawned().retain(|&p| p != pid);
}

/// Wait for a session process this process started, and forget its pid.
pub(crate) fn wait_child(mut c: Child) {
    let _ = c.wait();
    collected(c.id() as i32);
}

/// Collect `pid` when it is a session process this process started that
/// exited; true when it was.  A host that closed and opened again in one
/// process attaches to sessions it started itself, whose exit leaves a
/// zombie that still answers signal 0.
pub(crate) fn reap(pid: i32) -> bool {
    let mut s = spawned();
    if pid <= 1 || !s.contains(&pid) {
        return false;
    }
    // SAFETY: a non-blocking wait on one pid this process started; no
    // status is asked for.
    let done = unsafe { marspot_sys::waitpid(pid, std::ptr::null_mut(), marspot_sys::WNOHANG) } == pid;
    if done {
        s.retain(|&p| p != pid);
    }
    done
}

/// Everything the host keeps of session `id` on disk, once its process
/// is gone or let go of: its record, its screen regions, its session
/// directory and the launch files written for it.
pub(crate) fn forget(root: &Root, id: u64) {
    let _ = std::fs::remove_file(root.record(id));
    regions(root, id).delete();
    let _ = std::fs::remove_dir_all(root.session_dir(id));
    let _ = std::fs::remove_dir_all(root.launch_dir(id));
}

/// SIGHUP, the signal that closes a session for good, and wait for the
/// process to go: collected when this process started it, else up to
/// 10 s for it to disappear.
pub(crate) fn hang_up(pid: i32, child: Option<Child>) {
    if pid <= 1 {
        return;
    }
    // SAFETY: a signal to the session process this host started or attached.
    unsafe { marspot_sys::kill(pid, marspot_sys::SIGHUP) };
    if let Some(c) = child {
        wait_child(c);
        return;
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    // SAFETY: signal 0 only asks whether the pid exists.
    while !reap(pid) && unsafe { marspot_sys::kill(pid, 0) } == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Wait until the session's terminal has shown something (its shell's
/// prompt) before a command is typed into it, up to `limit`.
pub(crate) fn wait_drawn(root: &Root, id: u64, limit: Duration) {
    let regions = regions(root, id);
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        let drawn = grid_shm::peek_frame(&regions)
            .ok()
            .flatten()
            .is_some_and(|f| f.cells.iter().any(|c| c.ch != ' ' && c.ch != '\0'));
        if drawn {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_child_let_go_of_is_hung_up_and_collected_without_waiting_it_out() {
        let child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let pid = child.id() as i32;
        note_spawned(pid);
        drop(child);
        let t = Instant::now();
        hang_up(pid, None);
        assert!(t.elapsed() < Duration::from_secs(3), "a zombie is not taken for a live process: {:?}", t.elapsed());
        // SAFETY: a non-blocking wait on a pid this test started.
        assert_eq!(unsafe { marspot_sys::waitpid(pid, std::ptr::null_mut(), marspot_sys::WNOHANG) }, -1, "already collected");
    }

    #[test]
    fn a_child_this_library_did_not_start_is_never_reaped() {
        let mut child = Command::new("/bin/sh").args(["-c", "exit 7"]).spawn().unwrap();
        let pid = child.id() as i32;
        std::thread::sleep(Duration::from_millis(300));
        assert!(!reap(pid), "not one of the sessions started here");
        assert_eq!(child.wait().unwrap().code(), Some(7), "its owner still gets its status");
    }
}
