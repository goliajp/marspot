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
        // past `until`, one more look that does not sleep: what is ready
        // already is taken, not reported as a timeout
        let (ms, past) = match until {
            None => (-1, false),
            Some(t) => {
                let left = t.saturating_duration_since(Instant::now());
                // rounded up, so a wait never ends just short of `until`
                (left.as_micros().div_ceil(1000).min(i32::MAX as u128) as i32, left.is_zero())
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
        if past {
            return Ok(Ready::TimedOut);
        }
        // n == 0 before `until`: the next round looks once more at it
    }
}

pub(crate) fn woken() -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, "cancelled")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    fn past() -> Option<Instant> {
        Instant::now().checked_sub(Duration::from_millis(5))
    }

    #[test]
    fn a_deadline_already_past_still_takes_what_is_ready() {
        let (a, mut b) = UnixStream::pair().unwrap();
        let (wake, _held) = UnixStream::pair().unwrap();
        b.write_all(b"x").unwrap();
        assert_eq!(wait(a.as_raw_fd(), READ, wake.as_raw_fd(), past()).unwrap(), Ready::Fd);
    }

    #[test]
    fn a_deadline_already_past_with_nothing_ready_times_out_at_once() {
        let (a, _b) = UnixStream::pair().unwrap();
        let (wake, _held) = UnixStream::pair().unwrap();
        let t = Instant::now();
        assert_eq!(wait(a.as_raw_fd(), READ, wake.as_raw_fd(), past()).unwrap(), Ready::TimedOut);
        assert!(t.elapsed() < Duration::from_secs(1), "{:?}", t.elapsed());
    }
}
