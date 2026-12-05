//! A run the app counts until it ends: the command runs as a child, and
//! when it exits the app is told (`account.done`), so its account stops
//! counting it at once rather than when the count would expire.  This
//! process then ends as the command did: the same exit code, or the
//! same signal.
//!
//! While it waits, a terminal's interrupt and quit reach the command
//! from the terminal itself and are not passed on twice; a hangup or a
//! termination sent to this process is passed on to the command.

use std::process::{Command, ExitStatus};
use std::sync::atomic::{AtomicI32, Ordering};

use super::client;
use super::{Op, Request, Response};
use marspot_term::clean_spawn::CleanSpawn;

/// The command's pid while it runs; 0 before.
static CHILD: AtomicI32 = AtomicI32::new(0);

extern "C" fn pass_on(sig: marspot_sys::c_int) {
    let pid = CHILD.load(Ordering::Relaxed);
    if pid > 0 {
        // SAFETY: kill is async-signal-safe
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
pub fn run(mut cmd: Command, id: u64, name: &str) -> u8 {
    handle(marspot_sys::SIGINT, leave);
    handle(marspot_sys::SIGQUIT, leave);
    handle(marspot_sys::SIGHUP, pass_on);
    handle(marspot_sys::SIGTERM, pass_on);
    let mut child = match cmd.clean_spawn() {
        Ok(c) => c,
        Err(err) => {
            eprintln!("marspot-peer run: {name}: {err}");
            report(id);
            return 127;
        }
    };
    CHILD.store(child.id() as i32, Ordering::Relaxed);
    let status = child.wait();
    report(id);
    match status {
        Ok(s) => end_as(s),
        Err(err) => {
            eprintln!("marspot-peer run: waiting for {name}: {err}");
            1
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
