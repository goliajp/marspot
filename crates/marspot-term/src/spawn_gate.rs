//! Children start only while no descriptor of this process sits between
//! its creation and `FD_CLOEXEC`.
//!
//! macOS has no `SOCK_CLOEXEC` and no `pipe2`: a socket, a socket pair or
//! a pipe is made first and marked close-on-exec after, and a child that
//! another thread forks in between inherits it. A child holding one end
//! of a control socket keeps the other end from ever seeing EOF, and one
//! holding a pty's slave keeps the pty from seeing the hangup. So every
//! spawn, every exec of this image and every such two-step creation holds
//! the one lock below, and none happens inside another.
//!
//! A mutex rather than a read-write lock: std's `Command` makes the pipes
//! for a piped stdin, stdout or stderr the same two-step way, so two
//! spawns must not overlap either. Only the spawn holds it; waiting for
//! the child does not.

use std::io;
use std::os::fd::RawFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

static GATE: Mutex<()> = Mutex::new(());

fn hold() -> MutexGuard<'static, ()> {
    // the lock guards no data: a panic while holding it leaves nothing half done
    GATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `cmd.spawn()`, with no descriptor of this process half made.
pub fn spawn(cmd: &mut Command) -> io::Result<Child> {
    let _gate = hold();
    cmd.spawn()
}

/// `cmd.status()`: the child inherits the stdio it was given.
pub fn status(cmd: &mut Command) -> io::Result<ExitStatus> {
    spawn(cmd)?.wait()
}

/// `cmd.output()`, except that the stdio is always set here: stdin from
/// `/dev/null`, stdout and stderr captured.
pub fn output(cmd: &mut Command) -> io::Result<Output> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    spawn(cmd)?.wait_with_output()
}

/// The same three as methods, for a command built in one chain.
pub trait Gated {
    fn gated_spawn(&mut self) -> io::Result<Child>;
    fn gated_status(&mut self) -> io::Result<ExitStatus>;
    fn gated_output(&mut self) -> io::Result<Output>;
}

impl Gated for Command {
    fn gated_spawn(&mut self) -> io::Result<Child> {
        spawn(self)
    }

    fn gated_status(&mut self) -> io::Result<ExitStatus> {
        status(self)
    }

    fn gated_output(&mut self) -> io::Result<Output> {
        output(self)
    }
}

/// `cmd.exec()`: the next image starts with no descriptor half made.
/// Returns only when the exec failed.
pub fn exec(cmd: &mut Command) -> io::Error {
    replacing(|| cmd.exec())
}

/// Run `exec`, a replacement of this image by other means than a
/// `Command`, with no descriptor half made.
pub fn replacing<T>(exec: impl FnOnce() -> T) -> T {
    let _gate = hold();
    exec()
}

/// Run `make`, which creates descriptors and marks them close-on-exec,
/// with no child starting meanwhile. `make` must not spawn.
pub fn creating<T>(make: impl FnOnce() -> T) -> T {
    let _gate = hold();
    make()
}

/// What a child started from another thread found while a descriptor sat
/// in its window.
#[derive(Debug, PartialEq, Eq)]
pub struct WindowRun {
    /// The child found the descriptor open.
    pub saw: bool,
    /// The child had not started by the time the window closed.
    pub waited: bool,
}

/// How long the window stays open for a child that is not held back.
const WINDOW: Duration = Duration::from_secs(1);

/// For tests: run `create`, which calls `between(fd)` while `fd` sits
/// between its creation and `FD_CLOEXEC` (or, for a descriptor made
/// close-on-exec at once, while it is open). Meanwhile another thread
/// starts, through [`output`], a child that looks for `fd`.
pub fn child_inside_window(create: impl FnOnce(&mut dyn FnMut(RawFd))) -> WindowRun {
    let (tx, rx) = std::sync::mpsc::channel::<bool>();
    let mut looker = None;
    let mut early = None;
    create(&mut |fd| {
        let tx = tx.clone();
        looker = Some(std::thread::spawn(move || {
            let mut sh = Command::new("/bin/sh");
            sh.arg("-c").arg(format!("[ -e /dev/fd/{fd} ] && printf open; true"));
            let out = output(&mut sh).expect("/bin/sh runs");
            tx.send(out.stdout == b"open").expect("the test is waiting");
        }));
        early = rx.recv_timeout(WINDOW).ok();
    });
    let looker = looker.expect("create calls between");
    let waited = early.is_none();
    let saw = early.unwrap_or_else(|| rx.recv().expect("the child ran"));
    looker.join().expect("the looking thread");
    WindowRun { saw, waited }
}

#[cfg(test)]
#[path = "spawn_gate_scan_tests.rs"]
mod scan;

#[cfg(test)]
mod tests {
    use super::*;

    /// A pipe, marked close-on-exec only after `between`.
    fn pipe_in_two_steps(gated: bool, between: &mut dyn FnMut(RawFd)) {
        let make = |between: &mut dyn FnMut(RawFd)| {
            let mut fds = [0; 2];
            assert_eq!(unsafe { marspot_sys::pipe(fds.as_mut_ptr()) }, 0);
            between(fds[1]);
            for fd in fds {
                unsafe { marspot_sys::fcntl(fd, marspot_sys::F_SETFD, marspot_sys::FD_CLOEXEC) };
            }
            fds
        };
        let fds = if gated { creating(|| make(between)) } else { make(between) };
        for fd in fds {
            unsafe { marspot_sys::close(fd) };
        }
    }

    #[test]
    fn a_child_started_inside_an_ungated_window_inherits_the_descriptor() {
        // the probe can fail: without the gate the child lands in the window
        let run = child_inside_window(|between| pipe_in_two_steps(false, between));
        assert_eq!(run, WindowRun { saw: true, waited: false });
    }

    #[test]
    fn a_child_waits_out_a_gated_window_and_inherits_nothing() {
        let run = child_inside_window(|between| pipe_in_two_steps(true, between));
        assert_eq!(run, WindowRun { saw: false, waited: true });
    }

    #[test]
    fn output_captures_and_status_inherits() {
        let out = output(Command::new("/bin/echo").arg("x")).unwrap();
        assert_eq!(out.stdout, b"x\n");
        assert!(status(Command::new("/usr/bin/true").stdout(Stdio::null())).unwrap().success());
        assert!(!status(&mut Command::new("/usr/bin/false")).unwrap().success());
    }
}
