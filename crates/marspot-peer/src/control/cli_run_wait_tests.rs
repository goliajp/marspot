use std::os::unix::process::ExitStatusExt;
use std::time::{Duration, Instant};

use super::*;

/// A termination that comes after the handlers are in place but before
/// the command's pid is known still reaches the command.
#[test]
fn run_wait_passes_on_a_term_sent_while_the_command_starts() {
    let mut cmd = Command::new("sleep");
    cmd.arg("5");
    let t = Instant::now();
    let status = wait_for(&cmd, "sleep", || {
        // SAFETY: a signal to ourselves, which the handler passes on
        unsafe { marspot_sys::kill(marspot_sys::getpid(), marspot_sys::SIGTERM) };
        // another thread may take it: wait until its handler has run
        while PENDING.load(Ordering::SeqCst) == 0 {
            std::thread::yield_now();
        }
    })
    .unwrap();
    assert_eq!(status.signal(), Some(marspot_sys::SIGTERM), "{status:?}");
    assert!(t.elapsed() < Duration::from_secs(4), "the command ran to its end: {:?}", t.elapsed());
}

/// Once the command has exited its pid is forgotten: a signal that comes
/// while the app is told can never reach a process that took the pid.
#[test]
fn run_wait_forgets_the_pid_once_the_command_exited() {
    let status = wait_for(&Command::new("true"), "true", || {}).unwrap();
    assert_eq!(status.code(), Some(0));
    assert_eq!(CHILD.load(Ordering::Relaxed), 0);
}
