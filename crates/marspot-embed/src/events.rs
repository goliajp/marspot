//! The bounded queue the host takes events from: no callbacks, so the
//! library never runs the host's code and never waits on it.
//!
//! A pipe holds one byte exactly while events wait, so the host can put
//! `fd()` into its own kqueue or poll set.

use std::collections::VecDeque;
use std::os::fd::RawFd;
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::types::Event;

pub const CAPACITY: usize = 256;

pub struct Events {
    q: Mutex<VecDeque<Event>>,
    ready: Condvar,
    rd: RawFd,
    wr: RawFd,
}

impl Events {
    pub(crate) fn new() -> std::io::Result<Events> {
        let mut fds = [0; 2];
        // SAFETY: pipe writes two descriptors into the array.
        if unsafe { marspot_sys::pipe(fds.as_mut_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        for fd in fds {
            // SAFETY: plain flag changes on descriptors this owns.
            unsafe {
                marspot_sys::fcntl(fd, marspot_sys::F_SETFD, marspot_sys::FD_CLOEXEC);
                let fl = marspot_sys::fcntl(fd, marspot_sys::F_GETFL);
                marspot_sys::fcntl(fd, marspot_sys::F_SETFL, fl | marspot_sys::O_NONBLOCK);
            }
        }
        Ok(Events { q: Mutex::new(VecDeque::with_capacity(CAPACITY)), ready: Condvar::new(), rd: fds[0], wr: fds[1] })
    }

    /// Readable while events wait; for the host's own event loop.
    pub fn fd(&self) -> RawFd {
        self.rd
    }

    /// The next event, waiting up to `timeout` (`None`: no limit).
    pub fn next(&self, timeout: Option<Duration>) -> Option<Event> {
        let deadline = timeout.map(|t| Instant::now() + t);
        let mut q = self.q.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(ev) = self.pop(&mut q) {
                return Some(ev);
            }
            q = match deadline {
                None => self.ready.wait(q).unwrap_or_else(|e| e.into_inner()),
                Some(d) => {
                    let left = d.saturating_duration_since(Instant::now());
                    if left.is_zero() {
                        return None;
                    }
                    self.ready.wait_timeout(q, left).unwrap_or_else(|e| e.into_inner()).0
                }
            };
        }
    }

    pub fn try_next(&self) -> Option<Event> {
        let mut q = self.q.lock().unwrap_or_else(|e| e.into_inner());
        self.pop(&mut q)
    }

    fn pop(&self, q: &mut VecDeque<Event>) -> Option<Event> {
        let ev = q.pop_front()?;
        if q.is_empty() {
            let mut b = [0u8; 8];
            // SAFETY: a non-blocking read into a local buffer.
            unsafe { marspot_sys::read(self.rd, b.as_mut_ptr().cast(), b.len()) };
        }
        Some(ev)
    }

    /// Queue `ev`.  A full ring is emptied and holds one `Lagged`: the
    /// host rebuilds from `sessions()` rather than miss single events.
    pub(crate) fn push(&self, ev: Event) {
        let mut q = self.q.lock().unwrap_or_else(|e| e.into_inner());
        let was_empty = q.is_empty();
        if q.len() >= CAPACITY {
            q.clear();
            q.push_back(Event::Lagged);
        }
        q.push_back(ev);
        if was_empty {
            // SAFETY: one byte from a local, non-blocking.
            unsafe { marspot_sys::write(self.wr, [1u8].as_ptr().cast(), 1) };
        }
        self.ready.notify_all();
    }
}

impl Drop for Events {
    fn drop(&mut self) {
        // SAFETY: both descriptors are this queue's own.
        unsafe {
            marspot_sys::close(self.rd);
            marspot_sys::close(self.wr);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{SessionId, State};

    fn readable(fd: RawFd) -> bool {
        let mut p = marspot_sys::pollfd { fd, events: marspot_sys::POLLIN, revents: 0 };
        // SAFETY: one pollfd, no wait.
        unsafe { marspot_sys::poll(&mut p, 1, 0) == 1 }
    }

    fn ev(n: u64) -> Event {
        Event::SessionState { s: SessionId(n), state: State::Busy, tag: None }
    }

    #[test]
    fn the_fd_is_readable_exactly_while_events_wait() {
        let e = Events::new().unwrap();
        assert!(!readable(e.fd()));
        e.push(ev(1));
        e.push(ev(2));
        assert!(readable(e.fd()));
        assert_eq!(e.try_next(), Some(ev(1)));
        assert!(readable(e.fd()));
        assert_eq!(e.next(Some(Duration::from_millis(1))), Some(ev(2)));
        assert!(!readable(e.fd()));
        assert_eq!(e.next(Some(Duration::from_millis(10))), None);
    }

    #[test]
    fn a_full_ring_becomes_one_lagged_and_what_follows() {
        let e = Events::new().unwrap();
        for n in 0..CAPACITY as u64 {
            e.push(ev(n));
        }
        e.push(ev(999));
        assert_eq!(e.try_next(), Some(Event::Lagged));
        assert_eq!(e.try_next(), Some(ev(999)));
        assert_eq!(e.try_next(), None);
    }
}
