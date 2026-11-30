//! How a process a run takes down ended, from kqueue.
//!
//! The process is not ours to wait for -- it is a job of the pane's
//! shell -- but the kernel hands its wait status to anyone who may
//! signal it (`NOTE_EXITSTATUS`), queued at the exit, before the shell
//! has reaped it.

use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

use marspot_proc::{self as pidtree, ProcId};

/// One process's exit, armed while it is alive.
pub struct ExitWatch {
    kq: OwnedFd,
    pid: i32,
    status: Option<i32>,
}

impl ExitWatch {
    /// Watch `id`; None when it is already gone, its pid names another
    /// process by now, or the kernel refuses.
    pub fn new(id: ProcId) -> Option<ExitWatch> {
        // SAFETY: kqueue returns a new descriptor or -1.
        let raw = unsafe { libc::kqueue() };
        if raw < 0 {
            return None;
        }
        // SAFETY: `raw` is a descriptor nothing else owns, and from here
        // on `kq` does.
        let kq = unsafe {
            libc::fcntl(raw, libc::F_SETFD, libc::FD_CLOEXEC);
            OwnedFd::from_raw_fd(raw)
        };
        // SAFETY: an all-zero kevent is a valid value.
        let mut ev: libc::kevent = unsafe { std::mem::zeroed() };
        ev.ident = id.pid as libc::uintptr_t;
        ev.filter = libc::EVFILT_PROC;
        ev.flags = libc::EV_ADD | libc::EV_ONESHOT;
        ev.fflags = libc::NOTE_EXIT | libc::NOTE_EXITSTATUS;
        // SAFETY: one change, no events asked for.
        if unsafe { libc::kevent(kq.as_raw_fd(), &ev, 1, std::ptr::null_mut(), 0, std::ptr::null()) } != 0 {
            return None;
        }
        // armed on the pid; still the same process only if it still has
        // the start time it was decided on
        (pidtree::proc_id(id.pid) == Some(id)).then_some(ExitWatch { kq, pid: id.pid, status: None })
    }

    /// The wait status, once the exit has been queued.
    pub fn status(&mut self) -> Option<i32> {
        if self.status.is_none() {
            let zero = libc::timespec { tv_sec: 0, tv_nsec: 0 };
            // SAFETY: an all-zero kevent is a valid value.
            let mut ev: libc::kevent = unsafe { std::mem::zeroed() };
            // SAFETY: room for the one event asked for, and a zero timeout.
            let n = unsafe { libc::kevent(self.kq.as_raw_fd(), std::ptr::null(), 0, &mut ev, 1, &zero) };
            if n == 1 && ev.ident == self.pid as libc::uintptr_t {
                self.status = Some(ev.data as i32);
            }
        }
        self.status
    }
}

/// A wait status as a log field value: `0`, `1`, `signal:15`.
pub fn describe(status: Option<i32>) -> String {
    match status {
        Some(s) if libc::WIFSIGNALED(s) => format!("signal:{}", libc::WTERMSIG(s)),
        Some(s) if libc::WIFEXITED(s) => libc::WEXITSTATUS(s).to_string(),
        _ => "unknown".into(),
    }
}
