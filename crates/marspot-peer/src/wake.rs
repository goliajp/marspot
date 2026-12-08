//! Waits on a socket that another thread can end.
//!
//! A `shutdown` of a unix socket from another thread does not always
//! wake a thread that is just entering a read of it on macOS: the read
//! then sleeps until its own timeout.  So a wait that must be endable
//! polls two sockets: the one it works on, and one end of a socket pair
//! whose other end the ending thread closes.  A close of the other end
//! always wakes the poll.

use std::io;
use std::os::fd::RawFd;
use std::time::Instant;

use marspot_sys::{POLLIN, POLLOUT, c_short};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ready {
    /// `fd` is ready, or has ended: the read or write will not block.
    Fd,
    /// The other end of `wake` was closed.
    Woken,
    /// `until` passed first.
    TimedOut,
}

pub(crate) const READ: c_short = POLLIN;
pub(crate) const WRITE: c_short = POLLOUT;

/// Sleep until `fd` is ready for `events`, `wake` reads, or `until`
/// passes (None: no deadline).  A wake wins over a ready `fd`.
pub(crate) fn wait(fd: RawFd, events: c_short, wake: RawFd, until: Option<Instant>) -> io::Result<Ready> {
    loop {
        let ms = match until {
            None => -1,
            Some(t) => {
                let left = t.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Ok(Ready::TimedOut);
                }
                // rounded up, so a wait never ends just short of `until`
                left.as_micros().div_ceil(1000).min(i32::MAX as u128) as i32
            }
        };
        let mut p = [
            marspot_sys::pollfd { fd, events, revents: 0 },
            marspot_sys::pollfd { fd: wake, events: POLLIN, revents: 0 },
        ];
        // SAFETY: two valid pollfd entries, read and written by poll only
        let n = unsafe { marspot_sys::poll(p.as_mut_ptr(), 2, ms) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if p[1].revents != 0 {
            return Ok(Ready::Woken);
        }
        if p[0].revents != 0 {
            return Ok(Ready::Fd);
        }
        // n == 0: the deadline, checked at the top
    }
}

pub(crate) fn woken() -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, "cancelled")
}
