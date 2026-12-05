//! A process that replaces its own image takes along every descriptor
//! that lacks `FD_CLOEXEC` at the moment of the exec.
//!
//! A child started through `clean_spawn` drops what it was not handed,
//! but an exec of this process's own image has no child to do that: the
//! session's self-execv and the shell's self-update sweep the descriptor
//! table themselves and then exec. A descriptor another thread makes in
//! two steps (macOS has no `SOCK_CLOEXEC`, `pipe2` or `accept4`) and
//! catches between the sweep and the exec would live on in the new image.
//! So the sweep and the exec run under the lock below ([`replacing`]),
//! and each two-step creation runs under it too ([`creating`], [`pair`],
//! [`accept`]). A creation holds it for a couple of system calls, never
//! for a wait: [`accept`] waits for a connection outside it. Spawning a
//! child never takes it.
//!
//! Not covered: the pipes std makes inside `Command::spawn` (for piped
//! stdio, and the one that reports a failed exec) cannot be made under
//! this lock without holding it across the child's exec. One such pipe
//! end can reach the new image when a spawn on another thread races a
//! self-exec.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::{Mutex, MutexGuard, PoisonError};

static LOCK: Mutex<()> = Mutex::new(());

fn hold() -> MutexGuard<'static, ()> {
    // the lock guards no data: a panic while holding it leaves nothing half done
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Run `exec`, which sweeps the descriptors the new image does not carry
/// and replaces this image, with no descriptor half made meanwhile. On
/// success it does not return.
pub fn replacing<T>(exec: impl FnOnce() -> T) -> T {
    let _lock = hold();
    exec()
}

/// `cmd.exec()` under the lock. Returns only when the exec failed.
pub fn exec(cmd: &mut Command) -> io::Error {
    replacing(|| cmd.exec())
}

/// Run `make`, which creates descriptors and marks them close-on-exec,
/// with no exec of this image meanwhile. `make` must not block, spawn or
/// take this lock again.
pub fn creating<T>(make: impl FnOnce() -> T) -> T {
    let _lock = hold();
    make()
}

/// `UnixStream::pair()` under the lock.
pub fn pair() -> io::Result<(UnixStream, UnixStream)> {
    creating(UnixStream::pair)
}

/// `listener.accept()`, the connection made and marked close-on-exec
/// under the lock; the connection is blocking. The accept inside the
/// lock is non-blocking; when nothing is pending the wait for a
/// connection is a `poll` outside it.
/// The listener's flags are put back before the lock is let go, so an
/// exec of this image, which carries the session's listener into the
/// next one (perhaps an older build that accepts blocking), never finds
/// it non-blocking.
pub fn accept(listener: &UnixListener) -> io::Result<UnixStream> {
    accept_with(listener, &mut |_| {})
}

/// `listener.incoming()` through [`accept`].
pub fn incoming(listener: &UnixListener) -> impl Iterator<Item = io::Result<UnixStream>> + '_ {
    std::iter::repeat_with(move || accept(listener))
}

/// [`accept`]; `between` runs while the connection is not yet marked.
fn accept_with(listener: &UnixListener, between: &mut dyn FnMut(RawFd)) -> io::Result<UnixStream> {
    let lfd = listener.as_raw_fd();
    loop {
        // accept first and wait only when nothing is pending: a socket
        // that is not listening fails here at once, where a poll sleeps
        match creating(|| accept_marked(lfd, between)) {
            Ok(Some(fd)) => {
                let stream = UnixStream::from(fd);
                // an accepted socket inherits the listener's O_NONBLOCK on macOS;
                // a connection that cannot be set up is dropped, the listener kept
                if stream.set_nonblocking(false).is_ok() {
                    return Ok(stream);
                }
            }
            Ok(None) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => wait_readable(lfd)?,
            Err(e) => return Err(e),
        }
    }
}

/// One non-blocking accept on `lfd`, the connection marked close-on-exec
/// and the listener's flags put back as they were.
fn accept_marked(lfd: RawFd, between: &mut dyn FnMut(RawFd)) -> io::Result<Option<OwnedFd>> {
    // SAFETY: fcntl and accept on the listener's descriptor; no address asked for
    let fd = unsafe {
        let fl = marspot_sys::fcntl(lfd, marspot_sys::F_GETFL);
        if fl < 0 || marspot_sys::fcntl(lfd, marspot_sys::F_SETFL, fl | marspot_sys::O_NONBLOCK) < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = marspot_sys::accept(lfd, std::ptr::null_mut(), std::ptr::null_mut());
        let accept_err = io::Error::last_os_error();
        marspot_sys::fcntl(lfd, marspot_sys::F_SETFL, fl);
        if fd < 0 {
            return Err(accept_err);
        }
        fd
    };
    // SAFETY: just returned by accept, owned by nothing else
    let fd = unsafe { OwnedFd::from_raw_fd(fd) };
    between(fd.as_raw_fd());
    // SAFETY: fcntl on the descriptor above
    // a connection that cannot be marked is closed here, not handed out
    match unsafe { marspot_sys::fcntl(fd.as_raw_fd(), marspot_sys::F_SETFD, marspot_sys::FD_CLOEXEC) } {
        0 => Ok(Some(fd)),
        _ => Ok(None),
    }
}

/// Sleep until `lfd` has a connection pending, or an error to report.
fn wait_readable(lfd: RawFd) -> io::Result<()> {
    let mut p = marspot_sys::pollfd { fd: lfd, events: marspot_sys::POLLIN, revents: 0 };
    // SAFETY: one live pollfd
    if unsafe { marspot_sys::poll(&mut p, 1, -1) } < 0 {
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "exec_lock_tests.rs"]
mod tests;
