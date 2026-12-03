//! The grpcx service: the studio's registration, a device's call and
//! the studio's join, then two pumps that forward messages one for one.

use std::sync::Arc;
use std::time::Instant;

use grpcx::{Admitted, CallFuture, Metadata, Peer, RpcError, Server, Status, StatusCode, StreamRx, StreamTx, StreamingService};
use grpcx_crypto::Ed25519;
use grpcx_rt::{Either, Notify, race};
use marspot_remote_proto::relay::{self as rp, StudioMsg};

use crate::gate::{self, Held, Refused, Source, Via};
use crate::hub::{Hub, Refusal, Session};
use crate::stats;
use crate::{ROUTE_LEN, route_of};

pub struct Relay(pub Arc<Hub>);

fn status(code: StatusCode, message: impl Into<String>) -> Status {
    Status { code, message: message.into() }
}

fn meta<'a>(md: &'a Metadata, name: &str) -> Option<&'a [u8]> {
    md.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_slice())
}

fn hex_meta<const N: usize>(md: &Metadata, name: &str) -> Result<[u8; N], Status> {
    meta(md, name)
        .and_then(|v| std::str::from_utf8(v).ok())
        .and_then(rp::unhex)
        .and_then(|v| v.try_into().ok())
        .ok_or_else(|| status(StatusCode::InvalidArgument, format!("{name} missing or malformed")))
}

impl StreamingService for Relay {
    fn name(&self) -> &str {
        rp::SERVICE
    }

    fn call(&self, method: &str, md: &Metadata, tx: StreamTx, rx: StreamRx) -> CallFuture {
        self.call_from(method, md, &Peer::default(), tx, rx)
    }

    /// A wire message at most; one declaring more fails its call before
    /// it is buffered.
    fn max_message(&self) -> usize {
        rp::MAX_LINK_MESSAGE
    }

    fn call_from(&self, method: &str, md: &Metadata, peer: &Peer, tx: StreamTx, rx: StreamRx) -> CallFuture {
        let hub = Arc::clone(&self.0);
        let md = md.clone();
        let src = match gate::source(peer).and_then(|src| admit(&hub, peer, src).map(|()| src)) {
            Ok(src) => src,
            Err(r) => {
                let s = refused(&hub, r);
                return Box::pin(async move { Err(s) });
            }
        };
        match method {
            rp::STUDIO => Box::pin(async move { studio(&hub, &md, src, tx, rx).await.map(|()| Metadata::default()) }),
            rp::DEVICE => Box::pin(async move { device(&hub, &md, src, tx, rx).await.map(|()| Metadata::default()) }),
            rp::ACCEPT => Box::pin(async move { accept(&hub, &md, tx, rx).await.map(|()| Metadata::default()) }),
            _ => Box::pin(async { Err(status(StatusCode::Unimplemented, "no such call")) }),
        }
    }
}

/// The page check and the source's call rate for every call, an
/// `Accept` included: a token from the relay does not make a studio's
/// joins free.
fn admit(hub: &Hub, peer: &Peer, src: Source) -> Result<(), Refused> {
    hub.gate.origin(peer).and_then(|()| hub.gate.call(src, Instant::now()))
}

/// `server` for the listeners of one kind, checking every new
/// connection at the hub's gate, a TCP one before its TLS handshake and
/// a QUIC one once its address is validated; a refusal closes it and is
/// counted.  A connection that then starts no call in time is closed
/// too.
pub fn admitting(server: &Server, via: Via, hub: &Arc<Hub>) -> Server {
    let mut server = server.clone();
    server.set_first_call_within(Some(hub.limits.first_call_within));
    let hub = Arc::clone(hub);
    server.set_admit(move |peer| match hub.gate.connection(via, peer, Instant::now()) {
        Ok(conn) => Some(Box::new(conn) as Admitted),
        Err(_) => {
            stats::add(&hub.stats.connection_refused, 1);
            None
        }
    });
    server
}

fn refused(hub: &Hub, r: Refused) -> Status {
    let (counter, code, text) = match r {
        Refused::Origin => (&hub.stats.origin_refused, StatusCode::PermissionDenied, "this page may not connect"),
        Refused::Rate => (&hub.stats.rate_refused, StatusCode::ResourceExhausted, "too many calls from this address"),
        Refused::Share => (&hub.stats.share_refused, StatusCode::ResourceExhausted, "this address holds its share"),
        Refused::Forwarded => (&hub.stats.source_refused, StatusCode::InvalidArgument, "the front end named no client address"),
        Refused::Full => (&hub.stats.source_refused, StatusCode::ResourceExhausted, "the relay tracks as many addresses as it may"),
        Refused::Connections | Refused::Handshakes => (&hub.stats.connection_refused, StatusCode::ResourceExhausted, "too many connections from this address"),
    };
    stats::add(counter, 1);
    status(code, text)
}

fn gone(_: RpcError) -> Status {
    status(StatusCode::Cancelled, "the call ended")
}

/// Prove the route, hold it, and pass on each arrival until the studio
/// leaves or a newer registration of the route replaces this one.
async fn studio(hub: &Hub, md: &Metadata, src: Source, tx: StreamTx, rx: StreamRx) -> Result<(), Status> {
    let route: [u8; ROUTE_LEN] = hex_meta(md, rp::ROUTE)?;
    let key: [u8; 32] = hex_meta(md, rp::ROUTE_KEY)?;
    let mut challenge = [0u8; 32];
    grpcx_crypto::fill_random(&mut challenge).map_err(|_| status(StatusCode::Internal, "no randomness"))?;
    tx.send(&StudioMsg::Challenge(challenge).encode()).await.map_err(gone)?;
    let proof = grpcx_rt::timeout(hub.limits.join_within, rx.recv()).await.ok().and_then(|r| r.ok().flatten());
    let proved = match proof.as_deref().and_then(StudioMsg::decode) {
        Some(StudioMsg::Proof(sig)) => route_of(&key) == route && Ed25519::verify_fixed(&key, &rp::registration(&route, &challenge), &sig).is_ok(),
        _ => false,
    };
    if !proved {
        stats::add(&hub.stats.bad_registrations, 1);
        return Err(status(StatusCode::PermissionDenied, "the route is not proved"));
    }
    let _share = hub.gate.route(src).map_err(|r| refused(hub, r))?;
    let reg = hub.register(route).ok_or_else(|| status(StatusCode::ResourceExhausted, "the relay holds as many Macs as it may"))?;
    let served = serve_studio(&tx, &rx, &reg).await;
    hub.unregister(route, reg.generation);
    served
}

async fn serve_studio(tx: &StreamTx, rx: &StreamRx, reg: &crate::hub::Registration) -> Result<(), Status> {
    tx.send(&StudioMsg::Registered.encode()).await.map_err(gone)?;
    loop {
        let next = race(reg.arrivals.recv(), race(rx.recv(), reg.replaced.notified())).await;
        match next {
            Either::Left(Some(arrival)) => tx.send(&arrival.encode()).await.map_err(gone)?,
            // the studio sends nothing after its proof; anything else ends it
            Either::Right(Either::Left(Ok(Some(_)))) => {
                return Err(status(StatusCode::InvalidArgument, "unexpected message"));
            }
            Either::Right(Either::Right(())) => {
                return Err(status(StatusCode::Aborted, "replaced by a newer registration"));
            }
            _ => return Ok(()),
        }
    }
}

/// A device's call: announce it, wait for the studio to join, forward
/// what the device sends until either side ends.
async fn device(hub: &Hub, md: &Metadata, src: Source, tx: StreamTx, rx: StreamRx) -> Result<(), Status> {
    let route: [u8; ROUTE_LEN] = hex_meta(md, rp::ROUTE)?;
    let share = hub.gate.pending(src).map_err(|r| refused(hub, r))?;
    let s = match hub.arrive(route, Some(tx)) {
        Ok(s) => s,
        Err(Refusal::Offline(seen)) => {
            stats::add(&hub.stats.offline, 1);
            let text = seen.map_or(rp::OFFLINE.to_string(), |t| format!("{}; last seen {t}", rp::OFFLINE));
            return Err(status(StatusCode::Unavailable, text));
        }
        Err(Refusal::Busy) => {
            stats::add(&hub.stats.refused, 1);
            return Err(status(StatusCode::ResourceExhausted, "the route is busy"));
        }
    };
    let mut waiting = Waiting { hub, s: &s, joined: false, _share: share };
    let first = wait_for_join(&waiting, &rx).await?;
    waiting.joined = true;
    // the source's waiting place is given back at the join
    drop(waiting);
    let Some(studio_tx) = s.studio_tx.lock().unwrap_or_else(|p| p.into_inner()).take() else {
        return Err(status(StatusCode::Internal, "joined without a Mac"));
    };
    stats::add(&hub.stats.sessions, 1);
    stats::add(&hub.stats.joined, 1);
    let go_on = match first {
        Some(m) => forward(hub, &s, m, &studio_tx, &s.end_device).await,
        None => true,
    };
    if go_on {
        pump(hub, &s, &rx, &studio_tx, &s.end_device, false).await;
    }
    s.end();
    stats::sub(&hub.stats.sessions);
    match *s.refused.lock().unwrap_or_else(|p| p.into_inner()) {
        Some(why) => Err(status(StatusCode::PermissionDenied, why.status())),
        None => Ok(()),
    }
}

/// A device waiting for its studio.  However the wait ends short of the
/// join (the device left, the studio left, the time ran out, the call
/// was dropped with its connection), the place it held is given back
/// and the session ended.
struct Waiting<'a> {
    hub: &'a Hub,
    s: &'a Arc<Session>,
    joined: bool,
    _share: Held<'a>,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if !self.joined {
            self.hub.forget(self.s.id);
            self.s.end();
        }
    }
}

/// Wait for the join.  A device may send its first message before it:
/// that one is held and returned, and nothing more is read until the
/// join; a device that leaves or ends its side meanwhile is seen at
/// once (`closed`), and nothing piles up.
async fn wait_for_join(w: &Waiting<'_>, rx: &StreamRx) -> Result<Option<Vec<u8>>, Status> {
    let refused = |text: &str| {
        stats::add(&w.hub.stats.refused, 1);
        status(StatusCode::Unavailable, text)
    };
    let deadline = Instant::now() + w.hub.limits.join_within;
    let left = || deadline.saturating_duration_since(Instant::now());
    let s = w.s;
    let got = grpcx_rt::timeout(left(), race(s.joined.notified(), race(s.end_device.notified(), rx.recv()))).await;
    let first = match got {
        Err(_) => return Err(refused("your Mac did not answer")),
        Ok(Either::Left(())) => return Ok(None),
        Ok(Either::Right(Either::Left(()))) => return Err(refused("your Mac left")),
        Ok(Either::Right(Either::Right(Ok(Some(m))))) => m,
        Ok(Either::Right(Either::Right(_))) => {
            return Err(status(StatusCode::Cancelled, "the device left"));
        }
    };
    match grpcx_rt::timeout(left(), race(s.joined.notified(), race(s.end_device.notified(), rx.closed()))).await {
        Err(_) => Err(refused("your Mac did not answer")),
        Ok(Either::Left(())) => Ok(Some(first)),
        Ok(Either::Right(Either::Left(()))) => Err(refused("your Mac left")),
        Ok(Either::Right(Either::Right(()))) => Err(status(StatusCode::Cancelled, "the device left")),
    }
}

/// The studio's join of one session: forward what the studio sends to
/// the device until either side ends.
async fn accept(hub: &Hub, md: &Metadata, tx: StreamTx, rx: StreamRx) -> Result<(), Status> {
    let route: [u8; ROUTE_LEN] = hex_meta(md, rp::ROUTE)?;
    let token: [u8; rp::TOKEN_LEN] = hex_meta(md, rp::TOKEN)?;
    let id = meta(md, rp::SESSION).and_then(|v| std::str::from_utf8(v).ok()?.parse::<u64>().ok());
    let s = id.and_then(|id| hub.join(id, &route, &token)).ok_or_else(|| status(StatusCode::NotFound, "no such arrival"))?;
    let Some(device_tx) = s.device_tx.lock().unwrap_or_else(|p| p.into_inner()).take() else {
        return Err(status(StatusCode::Internal, "an arrival without its device"));
    };
    *s.studio_tx.lock().unwrap_or_else(|p| p.into_inner()) = Some(tx);
    s.joined.notify();
    pump(hub, &s, &rx, &device_tx, &s.end_studio, true).await;
    Ok(())
}

/// Forward `from` to `to` until `from` ends (a message over the cap
/// fails it), `to` stops taking, or the other pump ended the session.
/// From the studio, a refusal ends the session instead and is kept for
/// the device's call to end with.
async fn pump(hub: &Hub, s: &Session, from: &StreamRx, to: &StreamTx, ended: &Notify, from_studio: bool) {
    while !s.is_ended() {
        let m = match race(from.recv(), ended.notified()).await {
            Either::Left(Ok(Some(m))) => m,
            _ => break,
        };
        if from_studio && let Some((&rp::LINK_REFUSED, code)) = m.split_first() {
            *s.refused.lock().unwrap_or_else(|p| p.into_inner()) = rp::Refusal::from_code(code);
            break;
        }
        if !forward(hub, s, m, to, ended).await {
            break;
        }
    }
    s.end();
}

/// Pass one message on at the route's rate; false when the session
/// ended or `to` stopped taking.
async fn forward(hub: &Hub, s: &Session, m: Vec<u8>, to: &StreamTx, ended: &Notify) -> bool {
    if let Some(c) = &hub.capture {
        let _ = std::io::Write::write_all(&mut *c.lock().unwrap_or_else(|p| p.into_inner()), &m);
    }
    let wait = s.bucket.take(m.len(), Instant::now());
    if !wait.is_zero() {
        stats::add(&hub.stats.rate_waits, 1);
        if let Either::Right(()) = race(grpcx_rt::sleep(wait), ended.notified()).await {
            return false;
        }
    }
    match race(to.send(&m), ended.notified()).await {
        Either::Left(Ok(())) => {
            stats::add(&hub.stats.bytes, m.len() as u64);
            true
        }
        _ => false,
    }
}
