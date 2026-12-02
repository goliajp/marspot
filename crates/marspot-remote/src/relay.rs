//! Reaching devices through the relay: this process dials out, keeps
//! one standing registration for its route, and joins every device the
//! relay announces.  A joined device's call is a carrier like a direct
//! WebSocket, handed to the same handshake and service.
//!
//! The connection costs one ping every `KEEPALIVE` while nobody is
//! connected, and no other wake-up.  When the relay cannot be reached,
//! or drops the connection, the next try waits twice as long as the
//! last, from a second up to five minutes; a registration that held a
//! minute starts the wait over.  `relay.state` in the remote directory
//! says `registered <route id>` or `down <unix seconds>`.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use grpcx::{StreamRx, StreamTx};
use grpcx_crypto::Ed25519KeyPair;
use marspot_remote_proto::relay::{self as rp, LINK_DATA, LINK_PING, LINK_PONG};

use crate::link::{Got, Sink, Source};
use crate::studio_link::{StudioLink, recv_within, send_within};

/// Whether the relay at `addr` may be dialled: only on this machine
/// for now.  The connection to the relay is plain TCP, and over it an
/// on-path party could read the route id and pass a live registration
/// challenge through to the real studio; the records stay sealed either
/// way, but the route would be its to hold.  Until that connection has
/// TLS, a relay elsewhere is refused (`Err` says why).
pub fn dialable(addr: &str) -> Result<(), String> {
    use std::net::ToSocketAddrs;
    let at: Vec<_> = addr.to_socket_addrs().map_err(|e| format!("{addr} does not resolve: {e}"))?.collect();
    match at.iter().find(|a| !a.ip().is_loopback()) {
        _ if at.is_empty() => Err(format!("{addr} resolves to nothing")),
        Some(a) => Err(format!("{addr} is not on this machine ({a}); the relay connection has no TLS yet")),
        None => Ok(()),
    }
}

/// A message of a relayed call: a kind byte and its body.
pub fn link_message(m: &[u8]) -> io::Result<Got> {
    match m.split_first() {
        Some((&LINK_DATA, rest)) => Ok(Got::Message(rest.to_vec())),
        Some((&LINK_PING, rest)) => Ok(Got::Ping(rest.to_vec())),
        Some((&LINK_PONG, _)) => Ok(Got::Pong),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "a link message of no known kind")),
    }
}

pub fn link_put(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(body.len() + 1);
    m.push(kind);
    m.extend_from_slice(body);
    m
}

/// How often the standing connection is pinged while quiet.
pub const KEEPALIVE: Duration = Duration::from_secs(240);
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LAST_WAIT: Duration = Duration::from_secs(300);
const HELD: Duration = Duration::from_secs(60);

/// A joined device's call, receiving.
pub struct CallSource {
    rx: StreamRx,
    timeout: Option<Duration>,
}

/// A joined device's call, sending; a write the device does not take
/// within `write_within` fails.
pub struct CallSink {
    tx: StreamTx,
    write_within: Duration,
}

impl Source for CallSource {
    fn recv(&mut self) -> io::Result<Got> {
        let m = match self.timeout {
            Some(t) => recv_within(&self.rx, t)?,
            None => self.rx.blocking_recv().map_err(|e| io::Error::new(io::ErrorKind::ConnectionAborted, format!("{e:?}")))?,
        };
        match m {
            Some(m) => link_message(&m),
            None => Ok(Got::Closed),
        }
    }

    fn set_timeout(&mut self, t: Option<Duration>) -> io::Result<()> {
        self.timeout = t;
        Ok(())
    }
}

impl CallSink {
    fn put(&mut self, kind: u8, body: &[u8]) -> io::Result<()> {
        send_within(&self.tx, &link_put(kind, body), self.write_within)
    }
}

impl Sink for CallSink {
    fn send(&mut self, m: &[u8]) -> io::Result<()> {
        self.put(LINK_DATA, m)
    }

    fn ping(&mut self) -> io::Result<()> {
        self.put(LINK_PING, &[])
    }

    fn pong(&mut self, payload: &[u8]) -> io::Result<()> {
        self.put(LINK_PONG, payload)
    }

    fn close(&mut self) {
        self.tx.close();
    }

    fn refuse(&mut self, why: rp::Refusal) {
        let _ = self.put(rp::LINK_REFUSED, why.code().as_bytes());
        self.tx.close();
    }
}

/// Where and how to reach the relay.
pub struct Dial {
    pub addr: String,
    pub dir: PathBuf,
    pub route_key: Ed25519KeyPair,
    /// How long the handshake has, per read.
    pub handshake_within: Duration,
    pub write_within: Duration,
}

fn state(dir: &Path, line: &str) {
    let tmp = dir.join("relay.state.tmp");
    if std::fs::write(&tmp, format!("{line}\n")).is_ok() {
        let _ = std::fs::rename(&tmp, dir.join("relay.state"));
    }
}

/// Stay registered with the relay for good, handing each joined device
/// to `device` on a thread of its own.
pub fn run(d: &Dial, device: impl Fn(CallSource, CallSink) + Send + Sync + Clone + 'static) -> ! {
    let mut wait = FIRST_WAIT;
    loop {
        let since = Instant::now();
        match StudioLink::connect(&d.addr, &d.route_key, KEEPALIVE) {
            Ok(link) => {
                let route = rp::hex(&link.route());
                state(&d.dir, &format!("registered {route}"));
                eprintln!("marspot-remote: registered with the relay at {} for route {route}", d.addr);
                let why = serve(d, &link, &device);
                eprintln!("marspot-remote: the relay connection ended: {why}");
            }
            Err(e) => eprintln!("marspot-remote: the relay at {} is not reachable: {e}", d.addr),
        }
        state(&d.dir, &format!("down {}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_secs())));
        if since.elapsed() >= HELD {
            wait = FIRST_WAIT;
        }
        std::thread::sleep(wait);
        wait = (wait * 2).min(LAST_WAIT);
    }
}

fn serve(d: &Dial, link: &StudioLink, device: &(impl Fn(CallSource, CallSink) + Send + Sync + Clone + 'static)) -> String {
    loop {
        let (session, token) = match link.next_arrival() {
            Ok(Some(a)) => a,
            Ok(None) => return "the relay ended the registration".into(),
            Err(e) => return e.to_string(),
        };
        let (tx, rx) = match link.accept(session, &token) {
            Ok(c) => c,
            Err(e) => return e.to_string(),
        };
        let (src, sink) = (CallSource { rx, timeout: Some(d.handshake_within) }, CallSink { tx, write_within: d.write_within });
        let f = device.clone();
        let spawned = std::thread::Builder::new().name("device".into()).spawn(move || f(src, sink));
        if let Err(e) = spawned {
            eprintln!("marspot-remote: no thread for a device: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_relay_on_this_machine_is_dialled() {
        assert!(dialable("127.0.0.1:4433").is_ok());
        assert!(dialable("[::1]:4433").is_ok());
        assert!(dialable("192.0.2.1:4433").is_err(), "an address elsewhere");
        assert!(dialable("relay.invalid:4433").is_err(), "a name that does not resolve");
        assert!(dialable("no port").is_err());
    }
}
