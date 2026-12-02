//! The studio's side of the relay: one connection over the grpcx
//! WebSocket mux, the standing `Studio` call proved with the route key,
//! and an `Accept` call per arrived device.  Blocking, for threads.
//!
//! Only the studio's side of the relay's calls is here: the relay is
//! built for another machine and none of it is linked into this process.

use std::io;
use std::time::Duration;

use grpcx::{Liveness, Metadata, Method, RpcError, RpcKind, StreamChannel, StreamRx, StreamTx};
use grpcx_crypto::{Ed25519KeyPair, Hash, Sha256, TlsConfig};
use marspot_remote_proto::relay::{self as rp, ROUTE_LEN, StudioMsg, TOKEN_LEN};

use crate::relay_target::Target;

/// How long the relay has for each step of the registration.
const JOIN_WITHIN: Duration = Duration::from_secs(10);
const AUTHORITY: &str = "marspot-relay";

/// The route id of `route_key`: the first 16 bytes of a labelled
/// SHA-256, so a studio can prove a route is its own without showing
/// its identity.  The relay derives it the same way.
pub fn route_of(route_key: &[u8; 32]) -> [u8; ROUTE_LEN] {
    let mut h = Sha256::new();
    h.update(b"marspot-relay route\0");
    h.update(route_key);
    let mut d = [0u8; 32];
    h.finalize(&mut d);
    let mut r = [0u8; ROUTE_LEN];
    r.copy_from_slice(&d[..ROUTE_LEN]);
    r
}

fn liveness(keepalive: Duration) -> Liveness {
    Liveness { keepalive, idle_timeout: keepalive + JOIN_WITHIN * 3 }
}

pub fn method(name: &str) -> Method {
    Method { service: rp::SERVICE.into(), method: name.into(), kind: RpcKind::BidirectionalStreaming }
}

fn rpc(e: RpcError) -> io::Error {
    io::Error::new(io::ErrorKind::ConnectionAborted, format!("relay: {e:?}"))
}

/// `msg`'s next message within `within`; `Ok(None)` when the call
/// ended.
pub fn recv_within(rx: &StreamRx, within: Duration) -> io::Result<Option<Vec<u8>>> {
    match grpcx_rt::block_on(grpcx_rt::timeout(within, rx.recv())) {
        Ok(r) => r.map_err(rpc),
        Err(_) => Err(io::Error::new(io::ErrorKind::TimedOut, "relay: no answer in time")),
    }
}

/// Send within `within`: a peer that does not read in time is gone.
pub fn send_within(tx: &StreamTx, m: &[u8], within: Duration) -> io::Result<()> {
    match grpcx_rt::block_on(grpcx_rt::timeout(within, tx.send(m))) {
        Ok(r) => r.map_err(rpc),
        Err(_) => Err(io::Error::new(io::ErrorKind::TimedOut, "relay: the peer does not read")),
    }
}

/// A studio registered for its route.
pub struct StudioLink {
    ch: StreamChannel,
    route: [u8; ROUTE_LEN],
    // held so the standing call stays open
    _tx: StreamTx,
    rx: StreamRx,
}

impl StudioLink {
    /// Connect to a relay on this machine at `addr`, plain, and register
    /// the route of `key`.  `keepalive` is how often a quiet connection
    /// is pinged.  For tests and tools; the process dials with `dial`.
    pub fn connect(addr: &str, key: &Ed25519KeyPair, keepalive: Duration) -> io::Result<StudioLink> {
        let ch = StreamChannel::connect_ws_mux(addr, AUTHORITY, Some(liveness(keepalive))).map_err(rpc)?;
        Self::register(ch, key)
    }

    /// Resolve `target` once and connect to the first of its addresses
    /// that answers, over TLS with `tls` when the target asks for it,
    /// then register.
    pub fn dial(target: &Target, tls: Option<&TlsConfig>, key: &Ed25519KeyPair, keepalive: Duration) -> io::Result<StudioLink> {
        let addrs = target.resolve().map_err(|e| io::Error::new(io::ErrorKind::NotFound, e))?;
        let lv = Some(liveness(keepalive));
        let mut last = io::Error::new(io::ErrorKind::NotFound, "no address");
        for at in addrs {
            let ch = match (target, tls) {
                (Target::Tls { name, .. }, Some(tls)) => StreamChannel::connect_ws_mux_tls(at, tls, name, AUTHORITY, lv),
                (Target::Tls { .. }, None) => return Err(io::Error::new(io::ErrorKind::InvalidInput, "a TLS relay without a TLS config")),
                (Target::Plain { .. }, _) => StreamChannel::connect_ws_mux_at(at, &target.host(), AUTHORITY, lv),
            };
            match ch {
                Ok(ch) => return Self::register(ch, key),
                Err(e) => last = rpc(e),
            }
        }
        Err(last)
    }

    fn register(ch: StreamChannel, key: &Ed25519KeyPair) -> io::Result<StudioLink> {
        let public = key.public_key();
        let route = route_of(&public);
        let md = Metadata { headers: vec![(rp::ROUTE.into(), rp::hex(&route).into_bytes()), (rp::ROUTE_KEY.into(), rp::hex(&public).into_bytes())] };
        let (tx, rx) = ch.open(&method(rp::STUDIO), &md).map_err(rpc)?;
        let challenge = match recv_within(&rx, JOIN_WITHIN)?.as_deref().and_then(StudioMsg::decode) {
            Some(StudioMsg::Challenge(c)) => c,
            _ => {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "relay: no challenge"));
            }
        };
        send_within(&tx, &StudioMsg::Proof(key.sign(&rp::registration(&route, &challenge))).encode(), JOIN_WITHIN)?;
        match recv_within(&rx, JOIN_WITHIN)?.as_deref().and_then(StudioMsg::decode) {
            Some(StudioMsg::Registered) => Ok(StudioLink { ch, route, _tx: tx, rx }),
            _ => Err(io::Error::new(io::ErrorKind::PermissionDenied, "relay: the route was not registered")),
        }
    }

    pub fn route(&self) -> [u8; ROUTE_LEN] {
        self.route
    }

    /// The next device to join; `Ok(None)` when the relay ended the
    /// standing call.  Waits as long as it takes.
    pub fn next_arrival(&self) -> io::Result<Option<(u64, [u8; TOKEN_LEN])>> {
        loop {
            let Some(m) = self.rx.blocking_recv().map_err(rpc)? else {
                return Ok(None);
            };
            if let Some(StudioMsg::Arrive { session, token }) = StudioMsg::decode(&m) {
                return Ok(Some((session, token)));
            }
        }
    }

    /// Join the device of `session`.
    pub fn accept(&self, session: u64, token: &[u8; TOKEN_LEN]) -> io::Result<(StreamTx, StreamRx)> {
        let md = Metadata {
            headers: vec![
                (rp::ROUTE.into(), rp::hex(&self.route).into_bytes()),
                (rp::SESSION.into(), session.to_string().into_bytes()),
                (rp::TOKEN.into(), rp::hex(token).into_bytes()),
            ],
        };
        self.ch.open(&method(rp::ACCEPT), &md).map_err(rpc)
    }
}
