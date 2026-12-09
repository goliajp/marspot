//! A run the app counts until it ends: the command runs as a child, and
//! when it exits the app is told (`account.done`), so its account stops
//! counting it at once rather than when the count would expire.  This
//! process then ends as the command did: the same exit code, or the
//! same signal.
//!
//! While it waits, a terminal's interrupt and quit reach the command
//! from the terminal itself and are not passed on twice; a hangup or a
//! termination sent to this process is passed on to the command.  One
//! that comes while the command is being started waits until its pid is
//! known, and none is passed on once the command has exited: its pid is
//! forgotten before the zombie is reaped, so it can never name another
//! process.

use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};

use super::client;
use super::{Op, Request, Response};

/// The command's pid while it runs; 0 before and after.
static CHILD: AtomicI32 = AtomicI32::new(0);

/// The signals that came and are not passed on yet, one bit each.
static PENDING: AtomicU32 = AtomicU32::new(0);

/// The signals passed on to the command.
const PASSED: [marspot_sys::c_int; 2] = [marspot_sys::SIGHUP, marspot_sys::SIGTERM];

/// A signal is noted first and the pid read after, and whoever clears
/// its note passes it on: the handler where the pid is known, else
/// [`pass_pending`] once it is, so none is lost or passed twice.
extern "C" fn pass_on(sig: marspot_sys::c_int) {
    let bit = 1u32 << sig;
    PENDING.fetch_or(bit, Ordering::SeqCst);
    let pid = CHILD.load(Ordering::SeqCst);
    if pid > 0 && PENDING.fetch_and(!bit, Ordering::SeqCst) & bit != 0 {
        // SAFETY: kill is async-signal-safe
        unsafe { marspot_sys::kill(pid, sig) };
    }
}

/// Pass on to `pid`, now known, what came before it was.
fn pass_pending(pid: i32) {
    let pending = PENDING.swap(0, Ordering::SeqCst);
    for sig in PASSED.into_iter().filter(|s| pending & (1u32 << s) != 0) {
        // SAFETY: our own child, not yet reaped
        unsafe { marspot_sys::kill(pid, sig) };
    }
}

extern "C" fn leave(_: marspot_sys::c_int) {}

fn handle(sig: marspot_sys::c_int, f: extern "C" fn(marspot_sys::c_int)) {
    // SAFETY: both handlers only touch an atomic and call kill; a
    // handler, unlike an ignored signal, is reset in the child by exec
    unsafe { marspot_sys::signal(sig, f as usize as marspot_sys::sighandler_t) };
}

/// Run `cmd`, tell the app run `id` ended, and end as it did; the exit
/// code when it could not be started.
pub fn run(cmd: Command, id: u64, name: &str) -> u8 {
    let status = wait_for(&cmd, name, || {});
    report(id);
    match status {
        Ok(s) => end_as(s),
        Err(code) => code,
    }
}

/// Start `cmd` and wait for it, passing signals on while it runs;
/// `started` is called with the child started and its pid not yet
/// known to the handlers.  The exit code to end with where it could not
/// be started or waited for.
fn wait_for(cmd: &Command, name: &str, started: impl FnOnce()) -> Result<ExitStatus, u8> {
    handle(marspot_sys::SIGINT, leave);
    handle(marspot_sys::SIGQUIT, leave);
    for sig in PASSED {
        handle(sig, pass_on);
    }
    let mut child = marspot_term::launch::spawn(cmd, &Default::default()).map_err(|err| {
        eprintln!("marspot-peer run: {name}: {err}");
        127
    })?;
    started();
    let pid = child.id() as i32;
    CHILD.store(pid, Ordering::SeqCst);
    pass_pending(pid);
    let exited = exited(pid);
    CHILD.store(0, Ordering::SeqCst);
    exited.and_then(|()| child.wait()).map_err(|err| {
        eprintln!("marspot-peer run: waiting for {name}: {err}");
        1
    })
}

/// Wait until child `pid` has exited, leaving it unreaped: its pid
/// stays its own until it is.
fn exited(pid: i32) -> std::io::Result<()> {
    loop {
        // SAFETY: a zeroed siginfo for the kernel to fill
        let mut info: marspot_sys::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: our own child, a valid siginfo
        let r = unsafe { marspot_sys::waitid(marspot_sys::P_PID, pid as marspot_sys::id_t, &mut info, marspot_sys::WEXITED | marspot_sys::WNOWAIT) };
        if r == 0 {
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        if e.kind() != std::io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// Tell the app run `id` ended.  An app that does not know the op, or
/// cannot be reached, leaves the count to expire: nothing more to do.
fn report(id: u64) {
    let req = Request { op: Op::AccountDone { run: id }, caller_thread: None };
    let _: Result<Response, _> = client::call(&req);
}

/// The exit code for `s`; a command ended by a signal ends this process
/// by the same signal.
fn end_as(s: ExitStatus) -> u8 {
    use std::os::unix::process::ExitStatusExt;
    if let Some(code) = s.code() {
        return code as u8;
    }
    let Some(sig) = s.signal() else { return 1 };
    // SAFETY: the default action, then the signal to ourselves
    unsafe {
        marspot_sys::signal(sig, marspot_sys::SIG_DFL);
        marspot_sys::kill(marspot_sys::getpid(), sig);
    }
    128u8.wrapping_add(sig as u8)
}

#[cfg(test)]
#[path = "cli_run_wait_tests.rs"]
mod tests;
