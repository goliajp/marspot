//! A WebSocket over a blocking TCP stream, binary messages only: the
//! upgrade handshake and the framing come from grpcx-ws, the reads and
//! writes are here.  A reader and a writer half, so one thread can sleep
//! in a read while others write.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use grpcx_ws::{Frame, Handshake, Opcode, Reassembler, ReassemblyOutput};
use marspot_remote_proto::relay::{REFUSED, Refusal};

pub use crate::link::Got;
use crate::link::{Sink, Source};

/// The largest message either side takes: one wire frame at its cap,
/// sealed, with room to spare.
pub const MAX_MESSAGE: usize = 1024 * 1024;
/// The longest upgrade request or answer read.
const MAX_HEAD: usize = 8 * 1024;

fn bad(what: impl std::fmt::Debug) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("websocket: {what:?}"))
}

/// Read from `s`, giving up at `deadline`: each read waits only for
/// what is left of it, so a peer that trickles bytes gains nothing.
fn read_by(s: &mut TcpStream, deadline: Option<Instant>, buf: &mut [u8]) -> io::Result<usize> {
    if let Some(d) = deadline {
        let left = d.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "past the deadline"));
        }
        s.set_read_timeout(Some(left))?;
    }
    s.read(buf)
}

/// Read up to and including the blank line that ends an HTTP head.
fn read_head(s: &mut TcpStream, deadline: Option<Instant>) -> io::Result<Vec<u8>> {
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= MAX_HEAD {
            return Err(bad("head too long"));
        }
        if read_by(s, deadline, &mut b)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        head.push(b[0]);
    }
    Ok(head)
}

/// The `Origin` header's value, if the request has one.
fn origin(head: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(head).ok()?;
    text.split("\r\n").skip(1).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case("origin").then(|| v.trim())
    })
}

/// What an accepted connection must meet before it is upgraded.
pub struct Accept<'a> {
    /// When the upgrade and the handshake after it must be done.
    pub deadline: Instant,
    /// The longest a write may wait for the peer to read.
    pub write_within: Duration,
    /// The web pages that may connect.  A browser names the page it
    /// runs on in `Origin`; a native client sends none.
    pub origins: &'a [String],
}

pub struct Reader {
    stream: TcpStream,
    buf: Vec<u8>,
    re: Reassembler,
    deadline: Option<Instant>,
    /// A client takes a studio's refusal from its close frame.
    client: bool,
}

pub struct Writer {
    stream: TcpStream,
    /// A client masks what it sends; a server does not.
    client: bool,
}


/// Take the upgrade request on an accepted connection and answer it.
/// The reader keeps `a.deadline` until [`Reader::set_deadline`] lifts it.
pub fn accept(mut s: TcpStream, a: &Accept) -> io::Result<(Reader, Writer)> {
    s.set_write_timeout(Some(a.write_within))?;
    let head = read_head(&mut s, Some(a.deadline))?;
    if let Some(o) = origin(&head)
        && !a.origins.iter().any(|ok| ok == o)
    {
        let _ = s.write_all(b"HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\n\r\n");
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("a page at {o:?} is not one of ours")));
    }
    let asked = grpcx_ws::parse_client_handshake_request(&head).map_err(bad)?;
    let answer = Handshake { accept_key: grpcx_ws::derive_accept_key(&asked.request_key), ..Handshake::default() };
    s.write_all(grpcx_ws::build_server_handshake_response(&answer).as_bytes())?;
    let (mut r, w) = halves(s, false)?;
    r.deadline = Some(a.deadline);
    Ok((r, w))
}

/// Connect to `addr` and upgrade.
pub fn connect(addr: &str, path: &str) -> io::Result<(Reader, Writer)> {
    let mut s = TcpStream::connect(addr)?;
    let mut nonce = [0u8; 16];
    grpcx_crypto::fill_random(&mut nonce).map_err(bad)?;
    let key = base64(&nonce);
    let hs = Handshake { request_key: key.clone(), ..Handshake::default() };
    s.write_all(grpcx_ws::perform_client_handshake_request(addr, path, &hs).as_bytes())?;
    let head = read_head(&mut s, None)?;
    let got = grpcx_ws::parse_server_handshake_response(&head).map_err(bad)?;
    grpcx_ws::verify_accept_key(&key, &got.accept_key).map_err(bad)?;
    halves(s, true)
}

fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn halves(s: TcpStream, client: bool) -> io::Result<(Reader, Writer)> {
    s.set_nodelay(true)?;
    let w = Writer { stream: s.try_clone()?, client };
    Ok((Reader { stream: s, buf: Vec::new(), re: Reassembler::with_max_message(MAX_MESSAGE), deadline: None, client }, w))
}

impl Reader {
    /// How long a read may wait; None for as long as it takes.
    pub fn set_timeout(&self, t: Option<Duration>) -> io::Result<()> {
        self.stream.set_read_timeout(t)
    }

    /// When every read gives up, or None to wait per `set_timeout`.
    pub fn set_deadline(&mut self, d: Option<Instant>) {
        self.deadline = d;
    }

    /// The next binary message, ping or the end.  Text messages are not
    /// part of the protocol and are skipped.
    pub fn recv(&mut self) -> io::Result<Got> {
        loop {
            while let Some((frame, used)) = self.frame()? {
                self.buf.drain(..used);
                match self.re.feed(frame).map_err(bad)? {
                    ReassemblyOutput::Message(m) if m.kind == grpcx_ws::MessageKind::Binary => return Ok(Got::Message(m.payload)),
                    ReassemblyOutput::Control(f) if f.opcode == Opcode::Ping => return Ok(Got::Ping(f.payload)),
                    ReassemblyOutput::Control(f) if f.opcode == Opcode::Pong => return Ok(Got::Pong),
                    ReassemblyOutput::Control(f) if f.opcode == Opcode::Close => return self.closed(&f.payload),
                    _ => {}
                }
            }
            let mut chunk = [0u8; 16 * 1024];
            let n = read_by(&mut self.stream, self.deadline, &mut chunk)?;
            if n == 0 {
                return Ok(Got::Closed);
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }

    /// A close frame: a studio's refusal is an error that says it, as
    /// the relay's status does; any other close is the end.
    fn closed(&self, payload: &[u8]) -> io::Result<Got> {
        match payload.get(2..).and_then(|r| std::str::from_utf8(r).ok()) {
            Some(reason) if self.client && reason.starts_with(REFUSED) => Err(io::Error::new(io::ErrorKind::PermissionDenied, reason.to_string())),
            _ => Ok(Got::Closed),
        }
    }

    fn frame(&self) -> io::Result<Option<(Frame, usize)>> {
        match grpcx_ws::decode_frame_max(&self.buf, MAX_MESSAGE) {
            Ok(f) => Ok(Some(f)),
            Err(grpcx_ws::WsError::Truncated) => Ok(None),
            Err(e) => Err(bad(e)),
        }
    }
}

impl Writer {
    fn frame(&mut self, opcode: Opcode, payload: &[u8]) -> io::Result<()> {
        let mut mask = None;
        if self.client {
            let mut m = [0u8; 4];
            grpcx_crypto::fill_random(&mut m).map_err(bad)?;
            mask = Some(m);
        }
        let f = Frame { fin: true, opcode, mask, payload: payload.to_vec(), ..Frame::default() };
        let mut out = Vec::with_capacity(payload.len() + 14);
        grpcx_ws::encode_frame(&f, &mut out);
        self.stream.write_all(&out)
    }

    pub fn send(&mut self, payload: &[u8]) -> io::Result<()> {
        self.frame(Opcode::Binary, payload)
    }

    pub fn pong(&mut self, payload: &[u8]) -> io::Result<()> {
        self.frame(Opcode::Pong, payload)
    }

    pub fn ping(&mut self) -> io::Result<()> {
        self.frame(Opcode::Ping, &[])
    }

    /// Say goodbye and end both directions.
    pub fn close(&mut self) {
        self.close_with(&[]);
    }

    fn close_with(&mut self, payload: &[u8]) {
        let _ = self.frame(Opcode::Close, payload);
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
    }
}

impl Source for Reader {
    fn recv(&mut self) -> io::Result<Got> {
        Reader::recv(self)
    }

    // a read timeout replaces the deadline of the upgrade and handshake
    fn set_timeout(&mut self, t: Option<Duration>) -> io::Result<()> {
        self.deadline = None;
        Reader::set_timeout(self, t)
    }

    fn give_up_by(&mut self, d: Instant) -> io::Result<()> {
        self.deadline = Some(self.deadline.map_or(d, |e| e.min(d)));
        Ok(())
    }
}

impl Sink for Writer {
    fn send(&mut self, m: &[u8]) -> io::Result<()> {
        Writer::send(self, m)
    }

    fn ping(&mut self) -> io::Result<()> {
        Writer::ping(self)
    }

    fn pong(&mut self, payload: &[u8]) -> io::Result<()> {
        Writer::pong(self, payload)
    }

    fn close(&mut self) {
        Writer::close(self);
    }

    // the reason of the close frame says it in the relay's words, with
    // 1008, the close code for a policy refused
    fn refuse(&mut self, why: Refusal) {
        let mut payload = 1008u16.to_be_bytes().to_vec();
        payload.extend_from_slice(why.status().as_bytes());
        self.close_with(&payload);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_pads_like_the_rfc() {
        assert_eq!(super::base64(b"f"), "Zg==");
        assert_eq!(super::base64(b"fo"), "Zm8=");
        assert_eq!(super::base64(b"foo"), "Zm9v");
        assert_eq!(super::base64(&[0xff; 16]).len(), 24);
    }

    #[test]
    fn the_origin_header_is_found_in_any_case() {
        let head = b"GET / HTTP/1.1\r\nHost: x\r\nORIGIN: https://a.example\r\n\r\n";
        assert_eq!(super::origin(head), Some("https://a.example"));
        assert_eq!(super::origin(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n"), None);
    }
}
