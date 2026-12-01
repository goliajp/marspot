//! Watching the shell that started the message process: its exit ends
//! the process; its exec (a silent update keeps the pid) starts the
//! wait for the new image's hello.  One thread asleep in `kevent`.

use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::mpsc::SyncSender;

use marspot_sys as sys;

use super::daemon::Parent;

/// Start watching `pid`; each exec and the exit go to `tx` as `wrap`
/// makes them.  Fails when `pid` is already gone.
pub fn start<T: Send + 'static>(pid: i32, tx: SyncSender<T>, wrap: impl Fn(Parent) -> T + Send + 'static) -> io::Result<()> {
    // SAFETY: kqueue returns a new descriptor or -1.
    let fd = unsafe { sys::kqueue() };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the descriptor was just made and is owned here.
    let kq = unsafe { OwnedFd::from_raw_fd(fd) };
    let change = sys::kevent {
        ident: pid as sys::uintptr_t,
        filter: sys::EVFILT_PROC,
        flags: sys::EV_ADD | sys::EV_CLEAR,
        fflags: sys::NOTE_EXIT | sys::NOTE_EXEC,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    // SAFETY: one change, no events asked back.
    if unsafe { sys::kevent(kq.as_raw_fd(), &change, 1, std::ptr::null_mut(), 0, std::ptr::null()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    std::thread::Builder::new().name("mail-parent".into()).spawn(move || wait(kq, tx, wrap))?;
    Ok(())
}

fn wait<T>(kq: OwnedFd, tx: SyncSender<T>, wrap: impl Fn(Parent) -> T) {
    loop {
        let mut ev = sys::kevent { ident: 0, filter: 0, flags: 0, fflags: 0, data: 0, udata: std::ptr::null_mut() };
        // SAFETY: room for one event; no timeout, so it sleeps until one comes.
        let n = unsafe { sys::kevent(kq.as_raw_fd(), std::ptr::null(), 0, &mut ev, 1, std::ptr::null()) };
        if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted || n == 0 {
            continue;
        }
        if n < 0 {
            // the shell can no longer be watched: go, as when it exits
            let _ = tx.send(wrap(Parent::Exit));
            return;
        }
        let fflags = ev.fflags;
        if fflags & sys::NOTE_EXEC != 0 && tx.send(wrap(Parent::Exec)).is_err() {
            return;
        }
        if fflags & sys::NOTE_EXIT != 0 {
            let _ = tx.send(wrap(Parent::Exit));
            return;
        }
    }
}
