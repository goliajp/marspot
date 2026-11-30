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
pub(crate) fn claim(path: &Path) -> io::Result<Claim> {
    // std opens with O_CLOEXEC
    let mut file = File::options().read(true).write(true).create(true).truncate(false).open(path)?;
    let me = std::process::id();
    let mut unnamed_tries = 0;
    loop {
        // SAFETY: flock on a descriptor this function owns.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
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
fn claim_as_heir(path: &Path) -> io::Result<Claim> {
    let heir_file = marspot_term::owner::heir_path();
    let deadline = std::time::Instant::now() + HEIR_PATIENCE;
    loop {
        let claimed = claim(path)?;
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
    if let Some(file) = inherited_lock(&path) {
        let _ = LOCK.set(file);
        front::hold(&front::socket_path());
        return;
    }
    // the shell that asked keeps its window until this one says it is
    // there: one that asked from the same coalition is to keep it for
    // good unless this process has the coalition by then
    if heir && crate::identity::asked_from_inside() {
        crate::identity::take_coalition_or_exit();
    }
    let claimed = if heir { claim_as_heir(&path) } else { claim(&path) };
    match claimed {
        Ok(Claim::Ours(file)) => {
            let _ = LOCK.set(file);
            front::hold(&front::socket_path());
        }
        // started by a session to answer for it: another shell does
        Ok(Claim::Held(holder)) if heir || crate::resident::asked() => {
            lx_event!(
                "SHELL_NOT_NEEDED",
                "started to answer for the sessions, and a shell already does; exiting",
                holder_pid = holder.unwrap_or(0)
            );
            std::process::exit(0);
        }
        Ok(Claim::Held(holder)) => {
            lx_event!(
                "SHELL_ALREADY_RUNNING",
                "this state dir already has a shell; asked it to come forward and exiting",
                holder_pid = holder.unwrap_or(0)
            );
            // a holder binds the socket as it takes the lock: one still
            // starting reads this when it gets there
            if let Ok(mut stream) = marspot_term::uds_path::connect(front::socket_path()) {
                let _ = stream.write_all(front::request(std::process::id(), std::env::vars()).as_bytes());
            }
            // this launch is the one the system just let come forward;
            // pass that on by name as well
            if let Some(app) = holder
                .and_then(|pid| NSRunningApplication::runningApplicationWithProcessIdentifier(pid as libc::pid_t))
            {
                app.activateWithOptions(NSApplicationActivationOptions::empty());
            }
            std::process::exit(0);
        }
        Err(e) => panic!("cannot take the instance lock at {}: {e}", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::BufRead;
    use std::process::{Command, Stdio};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("marspot-lock-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("shell.lock")
    }

    fn held_by(path: &Path) -> Option<u32> {
        match claim(path).unwrap() {
            Claim::Held(pid) => pid,
            Claim::Ours(_) => panic!("the lock was free"),
        }
    }

    /// Run this test binary again as `role`, which the helper test
    /// below acts out.
    fn helper(role: &str, path: &Path) -> std::process::Child {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "instance::tests::helper_process", "--nocapture"])
            .env("MARSPOT_LOCK_ROLE", role)
            .env("MARSPOT_LOCK_PATH", path)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap()
    }

    /// The line a helper prints once it has done its part.
    fn said(child: &mut std::process::Child, key: &str) -> u32 {
        let out = std::io::BufReader::new(child.stdout.take().unwrap());
        for line in out.lines() {
            let line = line.unwrap();
            if let Some(v) = line.strip_prefix(key) {
                return v.trim().parse().unwrap();
            }
        }
        panic!("the helper never said {key}");
    }

    /// Not a test of its own: the other half of the two below.
    #[test]
    fn helper_process() {
        use std::os::unix::process::CommandExt;
        let Ok(role) = std::env::var("MARSPOT_LOCK_ROLE") else { return };
        let path = PathBuf::from(std::env::var("MARSPOT_LOCK_PATH").unwrap());
        match role.as_str() {
            // hold the lock, start a child the way the shell starts
            // its own, and stay
            "hold" => {
                let Claim::Ours(_file) = claim(&path).unwrap() else { panic!("not free") };
                let mut child = Command::new("/bin/sleep").arg("60").spawn().unwrap();
                println!("child={}", child.id());
                let _ = child.wait();
            }
            // hold the lock, then become a new image of this binary
            "exec" => {
                let Claim::Ours(_file) = claim(&path).unwrap() else { panic!("not free") };
                let err = Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "instance::tests::helper_process", "--nocapture"])
                    .env("MARSPOT_LOCK_ROLE", "after-exec")
                    .exec();
                panic!("exec failed: {err}");
            }
            // hold the lock and hand it to a new image of this binary,
            // which must find it held without claiming it
            "carry" => {
                let Claim::Ours(file) = claim(&path).unwrap() else { panic!("not free") };
                let _ = LOCK.set(file);
                front::hold(&path.with_file_name("front.sock"));
                let mut cmd = Command::new(std::env::current_exe().unwrap());
                cmd.args(["--exact", "instance::tests::helper_process", "--nocapture"]).env("MARSPOT_LOCK_ROLE", "carried");
                carry_lock(&mut cmd);
                panic!("exec failed: {}", cmd.exec());
            }
            "carried" => {
                let _file = inherited_lock(&path).expect("the lock was handed over");
                let _front = front::inherited(&path.with_file_name("front.sock")).expect("the front socket was handed over");
                println!("carried={}", std::process::id());
                std::thread::sleep(Duration::from_secs(60));
            }
            "after-exec" => {
                let Claim::Ours(_file) = claim(&path).unwrap() else { panic!("lost it across exec") };
                println!("held-again={}", std::process::id());
                std::thread::sleep(Duration::from_secs(60));
            }
            other => panic!("unknown role {other}"),
        }
    }

    /// A second claim is told who holds the lock, and the holder's
    /// child does not keep it once the holder is gone -- the bench-lock
    /// failure, where an inherited descriptor outlived its owner.
    #[test]
    fn a_second_claim_names_the_holder_and_a_child_does_not_keep_the_lock() {
        let path = scratch("child");
        let mut holder = helper("hold", &path);
        let child = said(&mut holder, "child=") as libc::pid_t;
        assert_eq!(held_by(&path), Some(holder.id()));
        holder.kill().unwrap();
        holder.wait().unwrap();
        // SAFETY: signal 0 only asks whether the pid exists.
        assert_eq!(unsafe { libc::kill(child, 0) }, 0, "the child is still running");
        let free = matches!(claim(&path).unwrap(), Claim::Ours(_));
        // SAFETY: the pid of the sleep the helper started and reported.
        unsafe { libc::kill(child, libc::SIGKILL) };
        assert!(free, "the holder's child kept the lock");
    }

    /// A launch cannot slip in while a shell that carries its lock
    /// over is between two images.
    #[test]
    fn a_carried_lock_is_held_through_the_exec() {
        let path = scratch("carry");
        let mut holder = helper("carry", &path);
        let pid = said(&mut holder, "carried=");
        assert_eq!(pid, holder.id(), "exec keeps the pid");
        assert_eq!(held_by(&path), Some(pid));
        holder.kill().unwrap();
        holder.wait().unwrap();
        assert!(matches!(claim(&path).unwrap(), Claim::Ours(_)), "the lock went with the process");
    }

    #[test]
    fn the_same_pid_holds_it_again_after_exec() {
        let path = scratch("exec");
        let mut holder = helper("exec", &path);
        let pid = said(&mut holder, "held-again=");
        assert_eq!(pid, holder.id(), "exec keeps the pid");
        assert_eq!(held_by(&path), Some(pid));
        holder.kill().unwrap();
        holder.wait().unwrap();
    }
}
