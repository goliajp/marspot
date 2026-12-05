//! The socket a launch that found the lock held asks the holder through
//! to come forward.
//!
//! It is bound the moment the lock is taken and carried over the same
//! execs the lock is, so that it is there for as long as the lock is
//! held.  A request that arrives before the holder serves it waits in
//! the socket's queue.  Bound only when the holder starts serving, a
//! shell a session started to answer for it lost every launch in the
//! hundred milliseconds it took to register: the launch found the lock
//! held, its connect was refused, and the app never came back.
//!
//! A holder that dies before it serves takes the queued requests with
//! it; those launches have exited, and nothing brings the app forward
//! for them.  Rare enough to accept: the next launch takes the lock.

use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, RawFd};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use marspot::{lx_event, lx_warn};
use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;

use super::set_cloexec;

/// Pid of a launch that asked us to come forward; 0 when none has.
static ASKED_BY: AtomicU32 = AtomicU32::new(0);
/// The dev seams (`MARSPOT_DEV_*`) the last such launch was started
/// with.  A resident shell that becomes the app on its request takes
/// them over: a test starts the app with a seam set, and the process
/// that answers is one that was started before it.
static ASKED_WITH: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());
const SEAM_PREFIX: &str = "MARSPOT_DEV_";

/// Bound by the holder of the lock, served from `serve`.
static LISTENER: OnceLock<UnixListener> = OnceLock::new();

/// Names the descriptor of the listener for the image this process is
/// about to become.
const FD_ENV: &str = "MARSPOT_SHELL_FRONT_FD";

/// What a launch that stands aside sends: its pid, then its seams.
pub(super) fn request(pid: u32, env: impl Iterator<Item = (String, String)>) -> String {
    let mut text = format!("{pid}\n");
    for (k, v) in env.filter(|(k, v)| k.starts_with(SEAM_PREFIX) && !v.contains('\n')) {
        text.push_str(&format!("{k}={v}\n"));
    }
    text
}

fn parse_request(text: &str) -> Option<(u32, Vec<(String, String)>)> {
    let mut lines = text.lines();
    let pid = lines.next()?.trim().parse().ok()?;
    let seams = lines
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| k.starts_with(SEAM_PREFIX))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    Some((pid, seams))
}

/// The seams of the launch that last asked this shell to come forward.
pub(crate) fn asked_with() -> Vec<(String, String)> {
    ASKED_WITH.lock().map(|g| g.clone()).unwrap_or_default()
}

pub(super) fn socket_path() -> PathBuf {
    marspot_term::paths::state_root().join("front.sock")
}

fn bind_at(path: &Path) -> std::io::Result<UnixListener> {
    // ours to replace: we hold the lock, so whoever bound it is gone
    let _ = std::fs::remove_file(path);
    marspot_term::uds_path::bind(path)
}

/// The listener number the previous image of this process handed
/// over, taken out of the environment.  Startup only: `hold_or_exit`
/// calls it before any thread is spawned.
pub(super) fn take_handed() -> Option<RawFd> {
    let fd = std::env::var(FD_ENV).ok()?.parse().ok();
    // SAFETY: the caller's: no other thread reads the environment yet
    unsafe { std::env::remove_var(FD_ENV) };
    fd
}

/// Right after the lock is taken: the listener `handed` over with the
/// lock when it is the one at `path`, or a new one.
pub(super) fn hold(path: &Path, handed: Option<RawFd>) {
    let listener = match handed.and_then(|fd| inherited(fd, path)) {
        Some(l) => l,
        None => match bind_at(path) {
            Ok(l) => l,
            Err(e) => {
                lx_warn!("shell.front.bind_failed", &format!("{e}"));
                return;
            }
        },
    };
    let _ = LISTENER.set(listener);
}

fn inherited(fd: RawFd, path: &Path) -> Option<UnixListener> {
    // SAFETY: the number came from this process's previous image, which
    // left that descriptor open for this one.
    let listener = unsafe { UnixListener::from_raw_fd(fd) };
    let same = listener.local_addr().ok().is_some_and(|a| a.as_pathname() == Some(path)) && listening(fd);
    if !same {
        // not the listener: whatever it is, it is not ours to close
        let _ = listener.into_raw_fd();
        return None;
    }
    set_cloexec(fd, true);
    Some(listener)
}

/// Whether `fd` listens, made to when it was only bound: one bound to
/// the path but not listening would refuse every launch.  macOS answers
/// `SO_ACCEPTCONN` with ENOPROTOOPT, so it cannot be asked; `listen` on
/// a listener only sets its backlog again and keeps what is queued, and
/// fails on a connected socket or anything that is not a socket.
fn listening(fd: RawFd) -> bool {
    // SAFETY: listen on a descriptor this process holds
    unsafe { libc::listen(fd, libc::SOMAXCONN) == 0 }
}

/// The listener this process holds, for a test to check what crossed.
#[cfg(test)]
pub(super) fn held() -> Option<&'static UnixListener> {
    LISTENER.get()
}

/// For this process's own exec that carries the lock over.
pub(super) fn carry(cmd: &mut std::process::Command) {
    if let Some(l) = LISTENER.get() {
        set_cloexec(l.as_raw_fd(), false);
        cmd.env(FD_ENV, l.as_raw_fd().to_string());
    }
}

/// After such an exec failed.
pub(super) fn keep_here() {
    if let Some(l) = LISTENER.get() {
        set_cloexec(l.as_raw_fd(), true);
    }
}

/// Answer launches that found the lock held, those that asked before
/// this was called first.  `wake` gets the main loop to look at what
/// arrived.  A shell that cannot bind still runs; a second launch then
/// exits without bringing it forward.
pub(crate) fn serve_front(wake: impl Fn() + Send + 'static) {
    if LISTENER.get().is_none() {
        // a shell started past the lock, which binds nothing until here
        hold(&socket_path(), None);
    }
    let Some(listener) = LISTENER.get() else { return };
    let serve = move || serve_on(listener, |pid, seams| answer(pid, seams, &wake));
    if let Err(e) = marspot_term::threads::Builder::new().name("l1-front".into()).spawn(serve) {
        lx_warn!("shell.front.thread_failed", &format!("{e}"));
    }
}

fn serve_on(listener: &UnixListener, mut asked: impl FnMut(u32, Vec<(String, String)>)) {
    for mut stream in marspot_term::exec_lock::incoming(listener).flatten() {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(1)));
        let mut text = String::new();
        if (&mut stream).take(16 * 1024).read_to_string(&mut text).is_err() {
            continue;
        }
        if let Some((pid, seams)) = parse_request(&text) {
            asked(pid, seams);
        }
    }
}

fn answer(pid: u32, seams: Vec<(String, String)>, wake: &impl Fn()) {
    if let Ok(mut with) = ASKED_WITH.lock() {
        *with = seams;
    }
    ASKED_BY.store(pid, Ordering::Release);
    match AS_RESIDENT.get() {
        Some(resume) => resume(),
        None => wake(),
    }
}

/// What a resident shell does when a launch that stood aside asks; the
/// app, which has windows, is woken on its main thread instead.
static AS_RESIDENT: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// From now on a launch that stands aside is answered by `resume`.
pub(crate) fn answer_as_resident(resume: impl Fn() + Send + Sync + 'static) {
    let _ = AS_RESIDENT.set(Box::new(resume));
}

/// Main thread: if a second launch asked, come to the front.
pub(crate) fn answer_front() {
    let pid = ASKED_BY.swap(0, Ordering::AcqRel);
    if pid == 0 {
        return;
    }
    lx_event!("SHELL_ACTIVATED_BY", "a second launch asked this shell to come forward", pid = pid);
    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    let windows = app.windows();
    // with every window in the dock, activating alone shows nothing
    if !windows.iter().any(|w| w.isVisible())
        && let Some(w) = windows.iter().find(|w| w.isMiniaturized())
    {
        w.deminiaturize(None);
    }
    // `activate()` only asks; the launch that stood aside was the active app
    marspot::app::dock::activate_over_others(&app);
}

#[cfg(test)]
mod tests;
