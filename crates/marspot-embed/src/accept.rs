//! Serving several listening sockets from one thread: a blocking
//! `poll` on them and on a pipe that says the set changed, then an
//! accept that never blocks.  The connections one wake takes, at most
//! [`ROUND_CONNS`] across all its sockets, are read within one short
//! [`Round`], so senders that are slow to write, or never write, hold
//! the serving thread up only that long together.

use std::io::Read;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::{Duration, Instant};

/// The most connections one wake takes, across all its sockets; the
/// rest wait in their sockets' queues for the next.
pub(crate) const ROUND_CONNS: usize = 64;

/// How long the connections one wake takes may take, together, to
/// send what they send.
pub(crate) const ROUND_LIMIT: Duration = Duration::from_millis(500);

/// The reading time of the connections one wake takes.
#[derive(Clone, Copy)]
pub(crate) struct Round(Instant);

impl Round {
    pub(crate) fn start() -> Round {
        Round(Instant::now() + ROUND_LIMIT)
    }

    /// `conn` read until the round is over; after that only what it
    /// has already sent.
    pub(crate) fn reader(self, conn: &UnixStream) -> std::io::BufReader<Bounded<'_>> {
        std::io::BufReader::new(Bounded { conn, until: self.0 })
    }
}

/// A connection whose reads end at a deadline.
pub(crate) struct Bounded<'a> {
    conn: &'a UnixStream,
    until: Instant,
}

impl Read for Bounded<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            // every connection of a round is taken at its start, so its
            // sender has had the whole round to write
            let _ = self.conn.set_nonblocking(true);
            return match (&*self.conn).read(buf) {
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => Err(std::io::ErrorKind::TimedOut.into()),
                r => r,
            };
        }
        // fails on macOS once the sender has closed, when a read cannot block
        let _ = self.conn.set_read_timeout(Some(left));
        (&*self.conn).read(buf)
    }
}

/// A pipe that wakes a thread blocked in [`wait_readable`].
pub(crate) struct Wake {
    rd: RawFd,
    wr: RawFd,
}

impl Wake {
    pub(crate) fn new() -> std::io::Result<Wake> {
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
        Ok(Wake { rd: fds[0], wr: fds[1] })
    }

    pub(crate) fn fd(&self) -> RawFd {
        self.rd
    }

    pub(crate) fn wake(&self) {
        // SAFETY: one byte from a local, non-blocking; a full pipe is
        // already a wake
        unsafe { marspot_sys::write(self.wr, [1u8].as_ptr().cast(), 1) };
    }

    pub(crate) fn drain(&self) {
        let mut b = [0u8; 64];
        // SAFETY: non-blocking reads into a local buffer.
        while unsafe { marspot_sys::read(self.rd, b.as_mut_ptr().cast(), b.len()) } > 0 {}
    }
}

impl Drop for Wake {
    fn drop(&mut self) {
        // SAFETY: both descriptors are this pipe's own.
        unsafe {
            marspot_sys::close(self.rd);
            marspot_sys::close(self.wr);
        }
    }
}

/// Block until one of `fds` is readable; which are.
pub(crate) fn wait_readable(fds: &[RawFd]) -> Vec<bool> {
    let mut p: Vec<marspot_sys::pollfd> = fds.iter().map(|&fd| marspot_sys::pollfd { fd, events: marspot_sys::POLLIN, revents: 0 }).collect();
    loop {
        // SAFETY: `p` holds `p.len()` pollfds for the call's length.
        let r = unsafe { marspot_sys::poll(p.as_mut_ptr(), p.len() as marspot_sys::nfds_t, -1) };
        if r >= 0 || std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            break;
        }
    }
    p.iter().map(|x| x.revents != 0).collect()
}

/// A listener that never blocks in `accept`: [`wait_readable`] blocks.
pub(crate) fn listen(l: &UnixListener) -> std::io::Result<()> {
    l.set_nonblocking(true)
}

/// The next connection waiting on `l`, if any, blocking for its reads;
/// read it through [`Round::reader`].
pub(crate) fn take(l: &UnixListener) -> Option<UnixStream> {
    let (conn, _) = l.accept().ok()?;
    // an accepted socket takes the listener's non-blocking flag.  This
    // fails on macOS once the sender has already closed its end, and
    // what it wrote is still there to read
    let _ = conn.set_nonblocking(false);
    Some(conn)
}

/// Up to [`ROUND_CONNS`] connections waiting on `ls`, one from each
/// in turn, so a flood on one socket does not crowd out the others;
/// each with the index of its listener, in the order taken.
pub(crate) fn take_round(ls: &[&UnixListener]) -> Vec<(usize, UnixStream)> {
    let mut out = Vec::new();
    let mut live: Vec<usize> = (0..ls.len()).collect();
    while !live.is_empty() && out.len() < ROUND_CONNS {
        live.retain(|&i| {
            if out.len() == ROUND_CONNS {
                return true;
            }
            take(ls[i]).map(|c| out.push((i, c))).is_some()
        });
    }
    out
}

/// The pid of the process at the other end of `conn`.
pub(crate) fn peer_pid(conn: &UnixStream) -> Option<i32> {
    let mut pid: i32 = 0;
    let mut len = std::mem::size_of::<i32>() as marspot_sys::socklen_t;
    // SAFETY: getsockopt writes at most `len` bytes into `pid`.
    let r = unsafe {
        marspot_sys::getsockopt(conn.as_raw_fd(), marspot_sys::SOL_LOCAL, marspot_sys::LOCAL_PEERPID, (&raw mut pid).cast(), &mut len)
    };
    (r == 0 && pid > 1).then_some(pid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A sender that wrote and closed before its connection is taken,
    /// as `marspot-peer send` does, is still read; a wake is told
    /// apart from a connection.
    #[test]
    fn a_connection_closed_before_it_is_taken_is_still_read() {
        let dir = std::env::temp_dir().join(format!("embed-accept-{}-{}", std::process::id(), marspot_peer::rand::hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("s.sock");
        let l = UnixListener::bind(&p).unwrap();
        listen(&l).unwrap();
        let w = Wake::new().unwrap();
        w.wake();
        assert_eq!(wait_readable(&[l.as_raw_fd(), w.fd()]), vec![false, true]);
        w.drain();
        let mut c = UnixStream::connect(&p).unwrap();
        c.write_all(b"one line\n").unwrap();
        drop(c);
        assert_eq!(wait_readable(&[l.as_raw_fd(), w.fd()]), vec![true, false]);
        let conn = take(&l).expect("taken");
        let mut r = Round::start().reader(&conn);
        let line = marspot_peer::control::read_line(&mut r).unwrap();
        assert_eq!(line, marspot_peer::control::LineRead::Line("one line".into()));
        assert!(take(&l).is_none(), "nothing more waits");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Senders that connect and never write hold one round up for its
    /// limit together, not each for its own; one that wrote is read.
    #[test]
    fn silent_senders_cost_one_round_together() {
        let dir = std::env::temp_dir().join(format!("embed-accept-{}-{}", std::process::id(), marspot_peer::rand::hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("s.sock");
        let l = UnixListener::bind(&p).unwrap();
        listen(&l).unwrap();
        let silent: Vec<UnixStream> = (0..8).map(|_| UnixStream::connect(&p).unwrap()).collect();
        let mut c = UnixStream::connect(&p).unwrap();
        c.write_all(b"spoken\n").unwrap();
        let round = Round::start();
        let conns: Vec<UnixStream> = take_round(&[&l]).into_iter().map(|(_, c)| c).collect();
        assert_eq!(conns.len(), 9);
        let t = Instant::now();
        let lines: Vec<_> = conns.iter().map(|c| marspot_peer::control::read_line(&mut round.reader(c))).collect();
        let took = t.elapsed();
        assert!(took < ROUND_LIMIT + Duration::from_millis(100), "{took:?}");
        assert!(lines[..8].iter().all(|r| r.is_err()), "the silent ones time out");
        assert_eq!(*lines[8].as_ref().unwrap(), marspot_peer::control::LineRead::Line("spoken".into()));
        drop((silent, c));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
