//! One streaming call over WebTransport from the device's side, the way
//! a browser makes it: a WebTransport session at grpcx's path, one
//! bidirectional stream per call carrying `grpcx/tcp-mux` records.
//!
//! For tests and the soak only; devices are browsers and apps.  A driver
//! thread owns the socket and wakes every few milliseconds while the
//! call lives, which is fine for a test and wrong for anything that
//! idles.

use std::io;
use std::net::UdpSocket;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use grpcx::{
    MUX_DATA, MUX_HEADERS, MUX_TRAILERS, Metadata, Status, StatusCode, WT_RPC_PATH, decode_header_list, decode_mux_frame,
    encode_header_list, encode_mux_frame, encode_request_headers, parse_trailers,
};
use grpcx_crypto::TlsConfig;
use grpcx_h3::{Connection as H3, Settings};
use grpcx_quic::{QuicConnection, StreamId, TransportParams};
use grpcx_wt::Session;

/// A WebTransport session that answers the relay and makes no call.
pub struct Silent {
    h3: H3,
    session: Session,
    sock: UdpSocket,
    epoch: Instant,
}

impl Silent {
    pub fn open(addr: &str, tls: &TlsConfig, server_name: &str) -> io::Result<Silent> {
        let (h3, sock, epoch) = dial("0.0.0.0:0", addr, tls, server_name)?;
        let (h3, session) = establish(h3, &sock, epoch, server_name)?;
        Ok(Silent { h3, session, sock, epoch })
    }

    /// Answer what came; `true` once the relay closed the session.
    pub fn closed(&mut self) -> io::Result<bool> {
        pump(&mut self.h3, &self.sock, self.epoch)?;
        self.session.poll(&mut self.h3).map_err(|_| bad("session"))?;
        Ok(self.session.is_closed())
    }
}

/// What the call gave.
#[derive(Debug)]
pub enum Event {
    Message(Vec<u8>),
    /// The call ended with this status (`Ok` for a clean end).
    End(Status),
}

enum Cmd {
    Send(Vec<u8>),
    Close,
}

pub struct DeviceCall {
    pub tx: DeviceTx,
    pub rx: DeviceRx,
}

/// The sending half; dropping it ends the request direction.
pub struct DeviceTx(Sender<Cmd>);

/// The receiving half.
pub struct DeviceRx(Receiver<Event>);

fn bad(what: &str) -> io::Error {
    io::Error::other(what.to_string())
}

fn record(frame: &[u8]) -> Vec<u8> {
    let mut r = (frame.len() as u32).to_be_bytes().to_vec();
    r.extend_from_slice(frame);
    r
}

struct Driver {
    h3: H3,
    session: Session,
    sid: StreamId,
    sock: UdpSocket,
    epoch: Instant,
    raw: Vec<u8>,
    data: Vec<u8>,
    events: Sender<Event>,
    /// The request direction ended.
    closed: bool,
}

impl DeviceCall {
    /// Open `service/method` at `addr` (UDP), trusting `tls`.
    pub fn open(addr: &str, tls: &TlsConfig, server_name: &str, service: &str, method: &str, md: &Metadata) -> io::Result<DeviceCall> {
        let local = if addr.starts_with('[') { "[::]:0" } else { "0.0.0.0:0" };
        DeviceCall::open_from(local, addr, tls, server_name, service, method, md)
    }

    /// [`open`](Self::open) from the local address `local`: a load
    /// test's way to appear as many sources.
    pub fn open_from(local: &str, addr: &str, tls: &TlsConfig, server_name: &str, service: &str, method: &str, md: &Metadata) -> io::Result<DeviceCall> {
        let (h3, sock, epoch) = dial(local, addr, tls, server_name)?;
        let (mut h3, mut session) = establish(h3, &sock, epoch, server_name)?;
        let sid = session.open_bi(&mut h3).map_err(|_| bad("stream open"))?.stream_id();
        let (etx, events) = mpsc::channel();
        let mut d = Driver { h3, session, sid, sock, epoch, raw: Vec::new(), data: Vec::new(), events: etx, closed: false };
        let hdrs = encode_request_headers(service, method, server_name, md);
        d.write(&record(&encode_mux_frame(1, MUX_HEADERS, false, &encode_header_list(&hdrs))), false)?;
        let (cmds, crx) = mpsc::channel();
        std::thread::Builder::new().name("wt-device".into()).spawn(move || d.run(&crx))?;
        Ok(DeviceCall { tx: DeviceTx(cmds), rx: DeviceRx(events) })
    }

    pub fn send(&self, m: &[u8]) -> io::Result<()> {
        self.tx.send(m)
    }

    pub fn recv(&self, within: Duration) -> io::Result<Event> {
        self.rx.recv(within)
    }

    pub fn close(&self) {
        self.tx.close();
    }
}

impl DeviceTx {
    pub fn send(&self, m: &[u8]) -> io::Result<()> {
        self.0.send(Cmd::Send(m.to_vec())).map_err(|_| bad("the call ended"))
    }

    /// End the request direction; the call ends when the server does.
    pub fn close(&self) {
        let _ = self.0.send(Cmd::Close);
    }
}

impl Drop for DeviceTx {
    fn drop(&mut self) {
        self.close();
    }
}

impl DeviceRx {
    /// The next event, or `TimedOut` after `within`.
    pub fn recv(&self, within: Duration) -> io::Result<Event> {
        match self.0.recv_timeout(within) {
            Ok(e) => Ok(e),
            Err(RecvTimeoutError::Timeout) => Err(io::ErrorKind::TimedOut.into()),
            Err(RecvTimeoutError::Disconnected) => Ok(Event::End(Status { code: StatusCode::Unavailable, message: "the connection ended".into() })),
        }
    }
}

/// Take what the socket has (waiting up to its read timeout for the
/// first datagram) and send what the connection has to say.
fn pump(h3: &mut H3, sock: &UdpSocket, epoch: Instant) -> io::Result<()> {
    let mut buf = [0u8; 65535];
    let now = epoch.elapsed().as_micros() as u64;
    while let Ok(n) = sock.recv(&mut buf) {
        for out in h3.pump_at(Some(&buf[..n]), now).map_err(|_| bad("connection error"))? {
            let _ = sock.send(&out);
        }
    }
    for out in h3.pump_at(None, now).map_err(|_| bad("connection error"))? {
        let _ = sock.send(&out);
    }
    Ok(())
}

fn dial(local: &str, addr: &str, tls: &TlsConfig, server_name: &str) -> io::Result<(H3, UdpSocket, Instant)> {
    let sock = UdpSocket::bind(local)?;
    sock.connect(addr)?;
    sock.set_read_timeout(Some(Duration::from_millis(5)))?;
    let quic = QuicConnection::new_client(tls, server_name, TransportParams::default().encode()).map_err(|_| bad("quic client"))?;
    let settings = Settings { enable_connect_protocol: true, h3_datagram: true, webtransport: true, ..Settings::default() };
    let h3 = H3::new_client(quic, settings).map_err(|_| bad("h3 client"))?;
    Ok((h3, sock, Instant::now()))
}

fn establish(mut h3: H3, sock: &UdpSocket, epoch: Instant, authority: &str) -> io::Result<(H3, Session)> {
    let deadline = Instant::now() + Duration::from_secs(10);
    let late = |what: &str| io::Error::new(io::ErrorKind::TimedOut, what.to_string());
    while !h3.peer_settings().is_some_and(|s| s.webtransport) {
        if Instant::now() > deadline {
            return Err(late("no server settings"));
        }
        pump(&mut h3, sock, epoch)?;
    }
    let mut session = Session::open(&mut h3, authority.as_bytes(), WT_RPC_PATH.as_bytes()).map_err(|_| bad("session open"))?;
    while !session.poll_open(&mut h3).map_err(|_| bad("session refused"))? {
        if Instant::now() > deadline {
            return Err(late("the session never opened"));
        }
        pump(&mut h3, sock, epoch)?;
    }
    Ok((h3, session))
}

impl Driver {
    fn pump(&mut self) -> io::Result<()> {
        pump(&mut self.h3, &self.sock, self.epoch)
    }

    fn write(&mut self, bytes: &[u8], fin: bool) -> io::Result<()> {
        self.session.write_stream(&mut self.h3, self.sid, bytes, fin).map(drop).map_err(|_| bad("stream write"))
    }

    fn run(mut self, cmds: &Receiver<Cmd>) {
        let status = loop {
            loop {
                let sent = match cmds.try_recv() {
                    Ok(Cmd::Send(m)) => {
                        let mut body = vec![0u8];
                        body.extend_from_slice(&(m.len() as u32).to_be_bytes());
                        body.extend_from_slice(&m);
                        self.write(&record(&encode_mux_frame(1, MUX_DATA, false, &body)), false)
                    }
                    // the end of the request is the mux frame's flag; the
                    // stream's own FIN alone is not read as one
                    Ok(Cmd::Close) | Err(mpsc::TryRecvError::Disconnected) if !self.closed => {
                        self.closed = true;
                        self.write(&record(&encode_mux_frame(1, MUX_DATA, true, &[])), true)
                    }
                    Ok(Cmd::Close) | Err(_) => break,
                };
                if sent.is_err() {
                    break;
                }
            }
            if let Err(e) = self.pump() {
                break Status { code: StatusCode::Unavailable, message: e.to_string() };
            }
            let (_, fin) = self.session.read_stream(&mut self.h3, self.sid, &mut self.raw);
            match self.records() {
                Ok(Some(s)) => break s,
                Ok(None) if fin => break Status { code: StatusCode::Unavailable, message: "the stream ended without a status".into() },
                Ok(None) => {}
                Err(s) => break s,
            }
        };
        let _ = self.events.send(Event::End(status));
        let _ = self.session.close(&mut self.h3, 0, b"");
        let _ = self.pump();
    }

    /// Hand out the messages of every whole record; the status once
    /// the trailers came.
    fn records(&mut self) -> Result<Option<Status>, Status> {
        let broken = |m: &str| Status { code: StatusCode::Internal, message: m.into() };
        let mut used = 0;
        let mut end = None;
        while self.raw.len() - used >= 4 {
            let n = u32::from_be_bytes(self.raw[used..used + 4].try_into().map_err(|_| broken("record"))?) as usize;
            if self.raw.len() - used < 4 + n {
                break;
            }
            let (_, ty, _, payload) = decode_mux_frame(&self.raw[used + 4..used + 4 + n]).map_err(|_| broken("mux frame"))?;
            match ty {
                MUX_DATA => self.data.extend_from_slice(payload),
                MUX_TRAILERS | MUX_HEADERS => {
                    let md = decode_header_list(payload).map_err(|_| broken("header list"))?;
                    if md.headers.iter().any(|(k, _)| k == "grpc-status") {
                        end = Some(parse_trailers(&md).map_err(|_| broken("trailers"))?.0);
                    }
                }
                _ => {}
            }
            used += 4 + n;
        }
        self.raw.drain(..used);
        while self.data.len() >= 5 {
            let n = u32::from_be_bytes(self.data[1..5].try_into().map_err(|_| broken("message"))?) as usize;
            if self.data.len() < 5 + n {
                break;
            }
            let _ = self.events.send(Event::Message(self.data[5..5 + n].to_vec()));
            self.data.drain(..5 + n);
        }
        Ok(end)
    }
}
