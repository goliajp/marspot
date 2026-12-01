//! One shell per state directory.
//!
//! A second launch against the same state dir used to come up as a full
//! app: its own core, the same saved windows, attached to the same
//! sessions, and the command socket of the first one unlinked from
//! under it.  Now the first shell holds an exclusive `flock` on a file
//! in the state root for as long as it lives, and a launch that finds
//! it held asks the holder to come to the front and exits.
//!
//! The lock belongs to the open file, so it goes when the process does
//! and there is no stale lock to clean up.  The descriptor is
//! close-on-exec: no child can keep the lock alive after the shell is
//! gone, and the shell's own `execv` for an update drops it and the new
//! image takes it again at the top of `main`.  A launch that slips into
//! that gap becomes the app and the re-exec'd shell bows out to it:
//! still one instance.
//!
//! A shell that puts itself away for its sessions, or comes back, must
//! not bow out: the launch that slipped in would be in another
//! coalition than the sessions.  Those execs carry the descriptor over
//! (`carry_lock`), and the lock is held without a gap.

mod front;
pub(crate) use front::{answer_as_resident, answer_front, asked_with, serve_front};

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::OnceLock;
use std::time::Duration;

use marspot::lx_event;
use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};

static LOCK: OnceLock<File> = OnceLock::new();
/// Whether a session started this shell at the request of one outside
/// its coalition.
static HEIR: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn is_heir() -> bool {
    HEIR.load(Ordering::Relaxed)
}
/// Names the descriptor of the lock for the image this process is
/// about to become.
const LOCK_FD_ENV: &str = "MARSPOT_SHELL_LOCK_FD";

fn set_cloexec(fd: std::os::fd::RawFd, on: bool) {
    // SAFETY: fcntl on a descriptor this process holds.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFD);
        let flags = if on { flags | libc::FD_CLOEXEC } else { flags & !libc::FD_CLOEXEC };
        libc::fcntl(fd, libc::F_SETFD, flags);
    }
}

/// For this process's own exec, right before it: the next image holds
/// the lock from its first instruction.
pub(crate) fn carry_lock(cmd: &mut std::process::Command) {
    if let Some(file) = LOCK.get() {
        set_cloexec(file.as_raw_fd(), false);
        cmd.env(LOCK_FD_ENV, file.as_raw_fd().to_string());
    }
    front::carry(cmd);
}

/// After such an exec failed: children must not inherit the lock.
pub(crate) fn keep_lock_here() {
    if let Some(file) = LOCK.get() {
        set_cloexec(file.as_raw_fd(), true);
    }
    front::keep_here();
}

/// The lock the previous image of this process handed over, if it did.
fn inherited_lock(path: &Path) -> Option<File> {
    use std::os::fd::{FromRawFd, IntoRawFd};
    use std::os::unix::fs::MetadataExt;
    let fd: std::os::fd::RawFd = std::env::var(LOCK_FD_ENV).ok()?.parse().ok()?;
    // SAFETY: startup path in main(), before any thread is spawned.
    unsafe { std::env::remove_var(LOCK_FD_ENV) };
    // SAFETY: the number came from this process's previous image, which
    // left that descriptor open for this one.
    let file = unsafe { File::from_raw_fd(fd) };
    let same = file.metadata().ok().zip(std::fs::metadata(path).ok()).is_some_and(|(a, b)| a.dev() == b.dev() && a.ino() == b.ino());
    if !same {
        // not the lock: whatever it is, it is not ours to close
        let _ = file.into_raw_fd();
        return None;
    }
    set_cloexec(fd, true);
    Some(file)
}

fn lock_path() -> PathBuf {
    marspot_term::paths::state_root().join("shell.lock")
}

pub(crate) enum Claim {
    Ours(File),
    /// Another process holds it; its pid, when the file already says.
    Held(Option<u32>),
}

/// Take the lock at `path`, or say who has it.
#[cfg(test)]
pub(crate) fn claim(path: &Path) -> io::Result<Claim> {
    claim_then(path, &|| {})
}

/// [`claim`], running `taken` once the lock is this process's and
/// before the file names it: a launch that reads the pid finds what
/// `taken` set up already there.
fn claim_then(path: &Path, taken: &dyn Fn()) -> io::Result<Claim> {
    // std opens with O_CLOEXEC
    let mut file = File::options().read(true).write(true).create(true).truncate(false).open(path)?;
    let me = std::process::id();
    let mut unnamed_tries = 0;
    loop {
        // SAFETY: flock on a descriptor this function owns.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            taken();
            file.set_len(0)?;
            file.seek(SeekFrom::Start(0))?;
            file.write_all(me.to_string().as_bytes())?;
            return Ok(Claim::Ours(file));
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::WouldBlock {
            return Err(err);
        }
        let mut text = String::new();
        file.seek(SeekFrom::Start(0))?;
        file.read_to_string(&mut text)?;
        match text.trim().parse::<u32>().ok() {
            // our own pid: we are the image a holder exec'd into, and a
            // child it forked just before has not reached its own exec
            // yet, so its copy of the old descriptor is still open
            Some(pid) if pid == me => {}
            Some(pid) => return Ok(Claim::Held(Some(pid))),
            // locked a moment ago, pid not written yet
            None if unnamed_tries < 20 => unnamed_tries += 1,
            None => return Ok(Claim::Held(None)),
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// How long an heir waits for the shell it takes over from to let go.
const HEIR_PATIENCE: Duration = Duration::from_secs(5);

/// A shell a session started on request: say that it is here, then
/// take the lock when the shell that asked lets go of it.
fn claim_as_heir(path: &Path, taken: &dyn Fn()) -> io::Result<Claim> {
    let heir_file = marspot_term::owner::heir_path();
    let deadline = std::time::Instant::now() + HEIR_PATIENCE;
    loop {
        let claimed = claim_then(path, taken)?;
        if matches!(claimed, Claim::Ours(_)) || std::time::Instant::now() >= deadline {
            let _ = std::fs::remove_file(&heir_file);
            return Ok(claimed);
        }
        if !heir_file.exists() {
            std::fs::write(&heir_file, std::process::id().to_string())?;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Take the lock at `lock` and bind the front socket at `front` with
/// it, before anything else the shell does at its start: a launch that
/// finds the lock held then always finds the socket to queue on.
/// `None` when the lock is now this process's; otherwise the holder,
/// as [`Claim::Held`] says it.
fn take(lock: &Path, front: &Path, heir: bool) -> io::Result<Option<Option<u32>>> {
    // bound before the lock file names this process: a launch that read
    // the pid in between connected to nothing, or to a dead shell's
    // socket file, and its request was lost.  A fresh claim: a listener
    // number left in the environment came with no lock, so it is not
    // taken
    let bind = || front::hold(front, None);
    let claimed = if heir { claim_as_heir(lock, &bind)? } else { claim_then(lock, &bind)? };
    match claimed {
        Claim::Ours(file) => {
            let _ = LOCK.set(file);
            Ok(None)
        }
        Claim::Held(holder) => Ok(Some(holder)),
    }
}

/// Become the shell of this state dir, or hand over to the one that is
/// and exit.  Nothing but the log line is written by a launch that
/// loses.
pub(crate) fn hold_or_exit() {
    let path = lock_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let heir = std::env::var_os(marspot_term::owner::HEIR_ENV).is_some();
    // SAFETY: startup path in main(), before any thread is spawned.
    unsafe { std::env::remove_var(marspot_term::owner::HEIR_ENV) };
    HEIR.store(heir, Ordering::Relaxed);
    let handed_front = front::take_handed();
    if let Some(file) = inherited_lock(&path) {
        let _ = LOCK.set(file);
        front::hold(&front::socket_path(), handed_front);
        return;
    }
    // the shell that asked keeps its window until this one says it is
    // there: one that asked from the same coalition is to keep it for
    // good unless this process has the coalition by then
    if heir && crate::identity::asked_from_inside() {
        crate::identity::take_coalition_or_exit();
    }
    let deadline = std::time::Instant::now() + LEAVING_PATIENCE;
    let mut leaving_said = false;
    loop {
        match take(&path, &front::socket_path(), heir) {
            Ok(None) => return,
            // started by a session to answer for it: another shell does
            Ok(Some(holder)) if heir || crate::resident::asked() => {
                lx_event!(
                    "SHELL_NOT_NEEDED",
                    "started to answer for the sessions, and a shell already does; exiting",
                    holder_pid = holder.unwrap_or(0)
                );
                std::process::exit(0);
            }
            Ok(Some(holder)) => match ask() {
                Ok(()) => stand_aside(holder, None),
                // a holder binds the socket before it names itself in the
                // lock file, so one that cannot be asked is on its way
                // out: the lock is free once it is gone, and this launch,
                // or the shell a session starts for its sessions, takes it
                Err(e) if std::time::Instant::now() < deadline => {
                    if !leaving_said {
                        leaving_said = true;
                        lx_event!(
                            "SHELL_HOLDER_LEAVING",
                            "the shell that holds the lock cannot be asked; waiting for it to let go",
                            holder_pid = holder.unwrap_or(0),
                            err = e
                        );
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(e) => stand_aside(holder, Some(e)),
            },
            Err(e) => panic!("cannot take the instance lock at {}: {e}", path.display()),
        }
    }
}

/// How long a launch waits for a shell that holds the lock and cannot
/// be asked to come forward to let go of it.
const LEAVING_PATIENCE: Duration = Duration::from_secs(5);

/// Ask the holder to come forward through its front socket.
fn ask() -> io::Result<()> {
    let mut stream = marspot_term::uds_path::connect(front::socket_path())?;
    stream.write_all(front::request(std::process::id(), std::env::vars()).as_bytes())
}

/// Leave the app to the holder and exit.
fn stand_aside(holder: Option<u32>, unasked: Option<io::Error>) -> ! {
    match unasked {
        None => lx_event!(
            "SHELL_ALREADY_RUNNING",
            "this state dir already has a shell; asked it to come forward and exiting",
            holder_pid = holder.unwrap_or(0)
        ),
        Some(e) => marspot::lx_warn!("shell.front.ask_failed", &format!("{e}"), holder_pid = holder.unwrap_or(0)),
    }
    // this launch is the one the system just let come forward; pass
    // that on by name as well
    if let Some(app) =
        holder.and_then(|pid| NSRunningApplication::runningApplicationWithProcessIdentifier(pid as libc::pid_t))
    {
        app.activateWithOptions(NSApplicationActivationOptions::empty());
    }
    std::process::exit(0)
}

#[cfg(test)]
mod tests;
