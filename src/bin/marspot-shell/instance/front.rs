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

use std::io::Read;
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd};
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

/// Right after the lock is taken: the listener the previous image of
/// this process handed over, or a new one.
pub(super) fn hold(path: &Path) {
    let listener = match inherited(path) {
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

pub(super) fn inherited(path: &Path) -> Option<UnixListener> {
    let fd: std::os::fd::RawFd = std::env::var(FD_ENV).ok()?.parse().ok()?;
    // SAFETY: startup path in main(), before any thread is spawned.
    unsafe { std::env::remove_var(FD_ENV) };
    // SAFETY: the number came from this process's previous image, which
    // left that descriptor open for this one.
    let listener = unsafe { UnixListener::from_raw_fd(fd) };
    let same = listener.local_addr().ok().is_some_and(|a| a.as_pathname() == Some(path));
    if !same {
        // not the listener: whatever it is, it is not ours to close
        let _ = listener.into_raw_fd();
        return None;
    }
    set_cloexec(fd, true);
    Some(listener)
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
        hold(&socket_path());
    }
    let Some(listener) = LISTENER.get() else { return };
    let serve = move || serve_on(listener, |pid, seams| answer(pid, seams, &wake));
    if let Err(e) = std::thread::Builder::new().name("l1-front".into()).spawn(serve) {
        lx_warn!("shell.front.thread_failed", &format!("{e}"));
    }
}

fn serve_on(listener: &UnixListener, mut asked: impl FnMut(u32, Vec<(String, String)>)) {
    for mut stream in listener.incoming().flatten() {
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
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn a_launch_that_stands_aside_passes_on_its_pid_and_its_seams_only() {
        let env = [("MARSPOT_DEV_CLOSE_SEQUENCE", "2,1"), ("HOME", "/Users/x"), ("MARSPOT_STATE_DIR", "/tmp/s")];
        let text = request(77, env.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        assert_eq!(text, "77\nMARSPOT_DEV_CLOSE_SEQUENCE=2,1\n");
        assert_eq!(parse_request(&text), Some((77, vec![("MARSPOT_DEV_CLOSE_SEQUENCE".into(), "2,1".into())])));
        // a shell from before the seams were sent
        assert_eq!(parse_request("77"), Some((77, vec![])));
        assert_eq!(parse_request("HOME=/x\n"), None);
    }

    /// A launch that asks while the holder is still starting -- the
    /// lock taken, nothing served yet -- is answered once it serves.
    /// The launch has exited by then.
    #[test]
    fn a_request_made_before_the_holder_serves_is_answered_when_it_does() {
        let dir = std::env::temp_dir().join(format!("marspot-front-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("front.sock");
        let listener = bind_at(&path).unwrap();
        {
            let mut launch = marspot_term::uds_path::connect(&path).expect("the socket is there as soon as the lock is");
            launch.write_all(request(4242, std::iter::empty()).as_bytes()).unwrap();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || serve_on(&listener, |pid, _| tx.send(pid).unwrap()));
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(4242));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
