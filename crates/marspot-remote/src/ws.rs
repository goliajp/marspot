//! A WebSocket over a blocking TCP stream, binary messages only: the
//! upgrade handshake and the framing come from grpcx-ws, the reads and
//! writes are here.  A reader and a writer half, so one thread can sleep
//! in a read while others write.

use std::io::{self, Read, Write};
use std::net::TcpStream;

use grpcx_ws::{Frame, Handshake, Opcode, Reassembler, ReassemblyOutput};

/// The largest message either side takes: one wire frame at its cap,
/// sealed, with room to spare.
pub const MAX_MESSAGE: usize = 1024 * 1024;
/// The longest upgrade request or answer read.
const MAX_HEAD: usize = 8 * 1024;

fn bad(what: impl std::fmt::Debug) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("websocket: {what:?}"))
}

/// Read up to and including the blank line that ends an HTTP head.
fn read_head(s: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() >= MAX_HEAD {
            return Err(bad("head too long"));
        }
        if s.read(&mut b)? == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        head.push(b[0]);
    }
    Ok(head)
}

pub struct Reader {
    stream: TcpStream,
    buf: Vec<u8>,
    re: Reassembler,
}

pub struct Writer {
    stream: TcpStream,
    /// A client masks what it sends; a server does not.
    client: bool,
}

/// What a read gave besides a message.
pub enum Got {
    Message(Vec<u8>),
    Ping(Vec<u8>),
    Closed,
}

/// Take the upgrade request on an accepted connection and answer it.
pub fn accept(mut s: TcpStream) -> io::Result<(Reader, Writer)> {
    let head = read_head(&mut s)?;
    let asked = grpcx_ws::parse_client_handshake_request(&head).map_err(bad)?;
    let answer = Handshake { accept_key: grpcx_ws::derive_accept_key(&asked.request_key), ..Handshake::default() };
    s.write_all(grpcx_ws::build_server_handshake_response(&answer).as_bytes())?;
    halves(s, false)
}

/// Connect to `addr` and upgrade.
pub fn connect(addr: &str, path: &str) -> io::Result<(Reader, Writer)> {
    let mut s = TcpStream::connect(addr)?;
    let mut nonce = [0u8; 16];
    grpcx_crypto::fill_random(&mut nonce).map_err(bad)?;
    let key = base64(&nonce);
    let hs = Handshake { request_key: key.clone(), ..Handshake::default() };
    s.write_all(grpcx_ws::perform_client_handshake_request(addr, path, &hs).as_bytes())?;
    let head = read_head(&mut s)?;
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
    Ok((Reader { stream: s, buf: Vec::new(), re: Reassembler::with_max_message(MAX_MESSAGE) }, w))
}

impl Reader {
    /// How long a read may wait; None for as long as it takes.
    pub fn set_timeout(&self, t: Option<std::time::Duration>) -> io::Result<()> {
        self.stream.set_read_timeout(t)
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
                    ReassemblyOutput::Control(f) if f.opcode == Opcode::Close => return Ok(Got::Closed),
                    _ => {}
                }
            }
            let mut chunk = [0u8; 16 * 1024];
            let n = self.stream.read(&mut chunk)?;
            if n == 0 {
                return Ok(Got::Closed);
            }
            self.buf.extend_from_slice(&chunk[..n]);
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

    /// Say goodbye and end both directions.
    pub fn close(&mut self) {
        let _ = self.frame(Opcode::Close, &[]);
        let _ = self.stream.shutdown(std::net::Shutdown::Both);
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
}
