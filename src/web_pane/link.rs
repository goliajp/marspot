//! Frames on a web pane's sockets, the host connection and the display
//! channel, read and written without ever blocking the compositor
//! thread that serves every web pane.

use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;

use madcawl_wire::{os, Frame, FrameError, MAX_FRAME};

use super::Note;

/// Why a pane's task stopped.
pub(super) enum End {
    /// The pane closed its end of the wake pipe
    Closed,
    Failed(Note),
}

pub(super) fn failed(what: &str, e: impl std::fmt::Display) -> End {
    End::Failed(Note::Failed(format!("{what}: {e}")))
}

/// What `e` says, for a note.
pub(super) fn why(e: &End) -> String {
    match e {
        End::Closed => "the pane closed".into(),
        End::Failed(Note::Failed(why)) => why.clone(),
        End::Failed(n) => n.to_string(),
    }
}

/// Frames on a socket, with the descriptors that come with them.
pub(super) struct Link {
    pub(super) s: UnixStream,
    buf: Vec<u8>,
    pub(super) fds: Vec<OwnedFd>,
    /// The bytes of the frame being sent, kept for the next
    out: Vec<u8>,
}

impl Link {
    /// Writes never block: a side that stops reading would otherwise
    /// hold the thread in `sendmsg`, and every other pane with it.
    /// Reads come only after `poll` says there is something.
    pub(super) fn new(s: UnixStream) -> Result<Link, End> {
        s.set_nonblocking(true).map_err(|e| failed("the socket", e))?;
        Ok(Link { s, buf: Vec::new(), fds: Vec::new(), out: Vec::new() })
    }

    pub(super) fn fd(&self) -> RawFd {
        self.s.as_raw_fd()
    }

    /// A frame that does not fit in the socket's buffer now ends the
    /// link: the other side has stopped reading.
    pub(super) fn send(&mut self, f: &Frame, fds: &[BorrowedFd]) -> Result<(), End> {
        self.out.clear();
        f.encode(&mut self.out);
        os::send(&self.s, &self.out, fds).map_err(|e| match e.kind() {
            io::ErrorKind::WouldBlock => failed("writing", "the other side stopped reading"),
            _ => failed("writing", e),
        })
    }

    /// A whole frame already read, if there is one.
    pub(super) fn ready(&mut self) -> Result<Option<Frame>, End> {
        match Frame::decode(&self.buf) {
            Ok((f, used)) => {
                self.buf.drain(..used);
                Ok(Some(f))
            }
            Err(FrameError::Short) => Ok(None),
            Err(e) => Err(failed("a bad frame", format!("{e:?}"))),
        }
    }

    /// One read of what is there; the other side is untrusted, so what
    /// it may make this side hold is bounded.
    pub(super) fn fill(&mut self) -> Result<(), End> {
        let mut chunk = [0u8; 16384];
        let n = match os::recv(&self.s, &mut chunk, &mut self.fds) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
            Err(e) => return Err(failed("reading", e)),
        };
        if n == 0 {
            return Err(failed("reading", "the other side hung up"));
        }
        if self.buf.len() + n > MAX_FRAME + 4 || self.fds.len() > os::MAX_FDS {
            return Err(failed("reading", "more than a frame's worth"));
        }
        self.buf.extend_from_slice(&chunk[..n]);
        Ok(())
    }
}

/// Empty a wake pipe; `Closed` once its writer has closed its end.
pub(super) fn drain(wake: RawFd) -> Result<(), End> {
    let mut b = [0u8; 64];
    // SAFETY: reads into a buffer of that length; the pipe does not block
    let n = unsafe { libc::read(wake, b.as_mut_ptr().cast(), b.len()) };
    match n {
        0 => Err(End::Closed),
        _ => Ok(()),
    }
}
