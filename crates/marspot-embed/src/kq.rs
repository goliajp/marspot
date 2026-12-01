//! The one kqueue the watch thread sleeps in.  Registrations may be
//! made from any thread; only the watch thread waits.

use std::ffi::CString;
use std::io;
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

use marspot_sys as sys;

/// `ident` of the user event that wakes the watch thread.
pub(crate) const WAKE: usize = 1;
/// `ident` of the timer that says the usage readings are due.
const POLL: usize = 2;

pub(crate) struct Kq(OwnedFd);

/// What one event said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Fired {
    Wake,
    /// the usage readings are due
    Poll,
    Exit(i32),
    Readable(RawFd),
    Vnode(RawFd),
}

fn ev(ident: usize, filter: i16, flags: u16, fflags: u32) -> sys::kevent {
    sys::kevent { ident, filter, flags, fflags, data: 0, udata: std::ptr::null_mut() }
}

impl Kq {
    pub(crate) fn new() -> io::Result<Kq> {
        // SAFETY: kqueue returns a new descriptor or -1.
        let fd = unsafe { sys::kqueue() };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the descriptor was just made and is owned here.
        let kq = Kq(unsafe { OwnedFd::from_raw_fd(fd) });
        kq.change(ev(WAKE, sys::EVFILT_USER, sys::EV_ADD | sys::EV_CLEAR, 0))?;
        Ok(kq)
    }

    fn fd(&self) -> RawFd {
        use std::os::fd::AsRawFd;
        self.0.as_raw_fd()
    }

    fn change(&self, e: sys::kevent) -> io::Result<()> {
        // SAFETY: one change, no events asked back.
        let r = unsafe { sys::kevent(self.fd(), &e, 1, std::ptr::null_mut(), 0, std::ptr::null()) };
        if r < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    pub(crate) fn wake(&self) {
        let _ = self.change(ev(WAKE, sys::EVFILT_USER, 0, sys::NOTE_TRIGGER));
    }

    /// Report [`Fired::Poll`] once, `secs` from now, in place of any
    /// set before.  The time counts while the machine sleeps, as the
    /// readings' age does: a timed wait's clock stops then.
    pub(crate) fn poll_after(&self, secs: u64) -> io::Result<()> {
        let mut e = ev(POLL, sys::EVFILT_TIMER, sys::EV_ADD | sys::EV_ONESHOT, sys::NOTE_SECONDS | sys::NOTE_MACH_CONTINUOUS_TIME);
        e.data = secs.min(i32::MAX as u64) as isize;
        self.change(e)
    }

    /// Report `pid`'s exit once.
    pub(crate) fn watch_exit(&self, pid: i32) -> io::Result<()> {
        self.change(ev(pid as usize, sys::EVFILT_PROC, sys::EV_ADD | sys::EV_ONESHOT, sys::NOTE_EXIT))
    }

    pub(crate) fn watch_read(&self, fd: RawFd) -> io::Result<()> {
        self.change(ev(fd as usize, sys::EVFILT_READ, sys::EV_ADD, 0))
    }

    pub(crate) fn unwatch_read(&self, fd: RawFd) {
        let _ = self.change(ev(fd as usize, sys::EVFILT_READ, sys::EV_DELETE, 0));
    }

    /// Open `path` for events only and report its writes, renames and
    /// removal.  Closing the returned descriptor ends the watch.
    pub(crate) fn watch_path(&self, path: &Path) -> io::Result<OwnedFd> {
        let c = CString::new(path.as_os_str().as_bytes())?;
        // SAFETY: a plain open of a NUL-terminated path.
        let fd = unsafe { sys::open(c.as_ptr(), sys::O_EVTONLY | sys::O_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: the descriptor was just opened and is owned here.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        let notes = sys::NOTE_WRITE | sys::NOTE_EXTEND | sys::NOTE_DELETE | sys::NOTE_RENAME | sys::NOTE_REVOKE;
        self.change(ev(fd as usize, sys::EVFILT_VNODE, sys::EV_ADD | sys::EV_CLEAR, notes))?;
        Ok(owned)
    }

    /// Wait for events, up to `timeout` (`None`: until one comes).
    pub(crate) fn wait(&self, timeout: Option<Duration>, out: &mut Vec<Fired>) -> io::Result<()> {
        let mut evs = [ev(0, 0, 0, 0); 32];
        let ts = timeout.map(|t| sys::timespec { tv_sec: t.as_secs() as _, tv_nsec: t.subsec_nanos() as _ });
        let tp = ts.as_ref().map_or(std::ptr::null(), |t| t as *const sys::timespec);
        // SAFETY: the buffer holds 32 events, as passed.
        let n = unsafe { sys::kevent(self.fd(), std::ptr::null(), 0, evs.as_mut_ptr(), evs.len() as _, tp) };
        if n < 0 {
            let e = io::Error::last_os_error();
            return if e.kind() == io::ErrorKind::Interrupted { Ok(()) } else { Err(e) };
        }
        out.clear();
        for e in &evs[..n as usize] {
            let (ident, filter) = (e.ident, e.filter);
            out.push(match filter {
                sys::EVFILT_USER => Fired::Wake,
                sys::EVFILT_TIMER => Fired::Poll,
                sys::EVFILT_PROC => Fired::Exit(ident as i32),
                sys::EVFILT_READ => Fired::Readable(ident as RawFd),
                _ => Fired::Vnode(ident as RawFd),
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_poll_timer_fires_once_at_its_time_and_a_later_one_replaces_it() {
        let kq = Kq::new().unwrap();
        let mut out = Vec::new();
        kq.poll_after(3_600).unwrap();
        kq.poll_after(1).unwrap();
        let t = std::time::Instant::now();
        kq.wait(Some(Duration::from_secs(10)), &mut out).unwrap();
        assert_eq!(out, [Fired::Poll]);
        assert!(t.elapsed() >= Duration::from_millis(900), "{:?}", t.elapsed());
        kq.wait(Some(Duration::from_millis(1_500)), &mut out).unwrap();
        assert!(out.is_empty(), "once: {out:?}");
    }
}
