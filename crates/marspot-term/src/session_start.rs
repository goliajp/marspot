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
/// sends anything, which it does once its loop runs, so once its shell
/// started.  An `Error` frame first is the session saying its shell did
/// not start, and is read off as the error; anything else is left
/// unread for the stream's reader.
pub fn await_shell(stream: &UnixStream, deadline: Instant) -> io::Result<()> {
    let fd = stream.as_raw_fd();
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
        // a frame is one write, and a header is shorter than any socket
        // buffer: a peek that saw data saw the whole header
        let kind = u32::from_le_bytes(head[4..8].try_into().unwrap_or_default());
        if n as usize == HEADER_LEN && kind == MsgType::Error as u32 {
            let mut s = stream;
            let said = Frame::read_from(&mut s)?.map(|f| String::from_utf8_lossy(&f.payload).into_owned());
            return Err(io::Error::other(said.unwrap_or_default()));
        }
        return Ok(());
    }
}

/// What a session whose shell did not start sends its client.
pub fn shell_failed_frame(cause: &str) -> Frame {
    Frame::new(MsgType::Error, cause.as_bytes().to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
