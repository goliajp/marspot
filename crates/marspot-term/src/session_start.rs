//! The two budgets of a new session process, and the wait for the second.
//!
//! A new `marspot-session` binds its socket and writes its entry first,
//! then starts the pane's shell (see `pty_spawn`), then runs its loop.
//! Who started it waits for each part on a budget of its own: the
//! socket and its handshake within [`BOOT`], which measures the process
//! itself, then its first frame within [`SHELL`], which measures the
//! shell's start.  A session whose shell did not start says why in an
//! `Error` frame to its first client and exits.

use std::io;
use std::os::fd::AsRawFd;
use std::os::raw::c_int;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use crate::shell_proto::{Frame, HEADER_LEN, MsgType};

/// From the spawn to an answered handshake: the exec of the session and
/// its setup before the bind, on a loaded machine.  Halving it once
/// turned slow boots into lost panes.
pub const BOOT: Duration = Duration::from_secs(10);

/// From the handshake to the first frame: the trampoline's own deadline,
/// after which the session says why, then the saved screen applied
/// before its loop runs, which [`BOOT`] covered when it came first.
pub const SHELL: Duration = Duration::from_secs(crate::pty_spawn::EXEC_DEADLINE.as_secs() + BOOT.as_secs());

/// Wait on `stream`, just handshaken with a new session, until it
/// sends a whole frame header, which it does once its loop runs, so once
/// its shell started.  An `Error` frame first is the session saying its
/// shell did not start, and is read off as the error; anything else is
/// left unread for the stream's reader.
pub fn await_shell(stream: &UnixStream, deadline: Instant) -> io::Result<()> {
    let fd = stream.as_raw_fd();
    // poll then reports the socket readable only once a whole header is
    // there or the session is gone: a header can arrive in two writes
    set_lowat(fd, HEADER_LEN)?;
    let kind = wait_header(fd, deadline);
    set_lowat(fd, 1)?;
    if kind? != MsgType::Error as u32 {
        return Ok(());
    }
    // a session that said why exits: its whole frame is then there, and
    // the timeout cannot be set (EINVAL, as for the mark)
    match stream.set_read_timeout(Some(deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(1)))) {
        Err(e) if e.kind() != io::ErrorKind::InvalidInput => return Err(e),
        _ => {}
    }
    let mut s = stream;
    let said = Frame::read_from(&mut s)?.map(|f| String::from_utf8_lossy(&f.payload).into_owned());
    Err(io::Error::other(said.unwrap_or_else(|| "it closed its socket before its shell started".into())))
}

/// The type of the first frame's header on `fd`, peeked once all of it
/// is there.
fn wait_header(fd: c_int, deadline: Instant) -> io::Result<u32> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, format!("its shell had not started after {SHELL:?}")));
        }
        let mut pfd = marspot_sys::pollfd { fd, events: marspot_sys::POLLIN, revents: 0 };
        // SAFETY: one pollfd on the stack
        let r = unsafe { marspot_sys::poll(&mut pfd, 1, left.as_millis().clamp(1, c_int::MAX as u128) as c_int) };
        if r < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if r == 0 {
            continue;
        }
        let mut head = [0u8; HEADER_LEN];
        // SAFETY: a peek into a buffer on the stack, from a socket we hold
        let n = unsafe { marspot_sys::recv(fd, head.as_mut_ptr().cast(), HEADER_LEN, marspot_sys::MSG_PEEK) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "it closed its socket before its shell started"));
        }
        if (n as usize) < HEADER_LEN {
            if pfd.revents & (marspot_sys::POLLHUP | marspot_sys::POLLERR) != 0 {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "it closed its socket inside a frame header"));
            }
            // a system whose poll ignores the low-water mark on a unix
            // socket (Linux): the rest of the header is being written
            continue;
        }
        return Ok(u32::from_le_bytes([head[4], head[5], head[6], head[7]]));
    }
}

fn set_lowat(fd: c_int, bytes: usize) -> io::Result<()> {
    let v = bytes as c_int;
    // SAFETY: setsockopt on a socket we hold, with a live c_int
    let r = unsafe {
        marspot_sys::setsockopt(
            fd,
            marspot_sys::SOL_SOCKET,
            marspot_sys::SO_RCVLOWAT,
            (&raw const v).cast(),
            size_of::<c_int>() as marspot_sys::socklen_t,
        )
    };
    if r == 0 {
        return Ok(());
    }
    let e = io::Error::last_os_error();
    // macOS takes no option on a socket its peer has closed (EINVAL): the
    // mark no longer matters, and the wait sees the close at once
    if e.kind() == io::ErrorKind::InvalidInput { Ok(()) } else { Err(e) }
}

/// What a session whose shell did not start sends its client.
pub fn shell_failed_frame(cause: &str) -> Frame {
    Frame::new(MsgType::Error, cause.as_bytes().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn the_first_frame_is_left_for_the_reader_and_an_error_is_the_cause() {
        let (a, mut b) = UnixStream::pair().unwrap();
        Frame::new(MsgType::GridReady, vec![1, 2]).write_to(&mut b).unwrap();
        await_shell(&a, Instant::now() + Duration::from_secs(5)).unwrap();
        let mut r = &a;
        assert_eq!(Frame::read_from(&mut r).unwrap().unwrap().msg_type, MsgType::GridReady, "left unread");

        let (a, mut b) = UnixStream::pair().unwrap();
        shell_failed_frame("the pane's shell did not start: no").write_to(&mut b).unwrap();
        let e = await_shell(&a, Instant::now() + Duration::from_secs(5)).unwrap_err();
        assert_eq!(e.to_string(), "the pane's shell did not start: no");

        // the session says why and exits before the wait begins
        let (a, mut b) = UnixStream::pair().unwrap();
        shell_failed_frame("the pane's shell did not start: gone").write_to(&mut b).unwrap();
        drop(b);
        let e = await_shell(&a, Instant::now() + Duration::from_secs(5)).unwrap_err();
        assert_eq!(e.to_string(), "the pane's shell did not start: gone");

        let (a, b) = UnixStream::pair().unwrap();
        drop(b);
        let e = await_shell(&a, Instant::now() + Duration::from_secs(5)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof);

        // a peer that stays and says nothing
        let (a, _b) = UnixStream::pair().unwrap();
        let t = Instant::now();
        let e = await_shell(&a, Instant::now() + Duration::from_millis(200)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::TimedOut);
        assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    }

    /// `frame`'s bytes written in two parts, the first `cut` bytes of its
    /// header now and the rest after a pause, or never with `close`.
    fn split(frame: Frame, cut: usize, close: bool) -> (UnixStream, std::thread::JoinHandle<()>) {
        let (a, mut b) = UnixStream::pair().unwrap();
        let mut bytes = Vec::new();
        frame.write_to(&mut bytes).unwrap();
        b.write_all(&bytes[..cut]).unwrap();
        let rest = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            if !close {
                b.write_all(&bytes[cut..]).unwrap();
                std::thread::sleep(Duration::from_secs(2));
            }
        });
        (a, rest)
    }

    #[test]
    fn a_header_in_two_parts_is_read_whole_before_deciding() {
        let (a, rest) = split(shell_failed_frame("the pane's shell did not start: stalled"), 5, false);
        let e = await_shell(&a, Instant::now() + Duration::from_secs(5)).unwrap_err();
        assert_eq!(e.to_string(), "the pane's shell did not start: stalled");
        rest.join().unwrap();

        let (a, rest) = split(Frame::new(MsgType::GridReady, vec![9]), 3, false);
        await_shell(&a, Instant::now() + Duration::from_secs(5)).unwrap();
        let mut r = &a;
        let f = Frame::read_from(&mut r).unwrap().unwrap();
        assert_eq!((f.msg_type, f.payload), (MsgType::GridReady, vec![9]), "left unread, whole");
        rest.join().unwrap();

        let (a, rest) = split(Frame::new(MsgType::GridReady, vec![9]), 3, true);
        let e = await_shell(&a, Instant::now() + Duration::from_secs(5)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof, "{e}");
        rest.join().unwrap();
    }
}
