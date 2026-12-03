//! Who is online and which device sessions are being joined.
//!
//! One lock over three bounded maps: the studios by route, the time
//! each route's studio was last seen, and the arrivals waiting for
//! their studio's `Accept`.  Nothing here is awaited under the lock.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use grpcx::StreamTx;
use grpcx_rt::{Notify, Receiver, Sender};
use marspot_remote_proto::relay::{StudioMsg, TOKEN_LEN};

use crate::bucket::Bucket;
use crate::stats::{self, Stats};
use crate::{ARRIVALS, BURST, Limits, RATE, ROUTE_LEN, SEEN, unix_now};

type Route = [u8; ROUTE_LEN];

struct Studio {
    generation: u64,
    arrivals: Sender<StudioMsg>,
    /// Told when a newer registration replaced this one.
    replaced: Arc<Notify>,
    sessions: Arc<AtomicUsize>,
    bucket: Arc<Bucket>,
}

/// One device session from its arrival to its end.
pub struct Session {
    pub id: u64,
    route: Route,
    token: [u8; TOKEN_LEN],
    /// Each side's sending half, handed to the other side's pump.
    pub device_tx: Mutex<Option<StreamTx>>,
    pub studio_tx: Mutex<Option<StreamTx>>,
    /// The studio joined.
    pub joined: Notify,
    /// Either side ended: each pump has its own signal.
    ended: AtomicBool,
    pub end_device: Notify,
    pub end_studio: Notify,
    /// Why the studio refused the device's handshake, set before the
    /// session ends: the device's call ends with it.
    pub refused: Mutex<Option<marspot_remote_proto::relay::Refusal>>,
    pub bucket: Arc<Bucket>,
    sessions: Arc<AtomicUsize>,
}

impl Session {
    /// End both pumps; once.
    pub fn end(&self) {
        if !self.ended.swap(true, Ordering::AcqRel) {
            self.end_device.notify();
            self.end_studio.notify();
        }
    }

    pub fn is_ended(&self) -> bool {
        self.ended.load(Ordering::Acquire)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.sessions.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Why a device was not let through.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// No studio holds the route; when it was last seen, if it was.
    Offline(Option<u64>),
    /// A cap was reached.
    Busy,
}

pub struct Registration {
    pub generation: u64,
    pub arrivals: Receiver<StudioMsg>,
    pub replaced: Arc<Notify>,
}

#[derive(Default)]
struct Inner {
    studios: HashMap<Route, Studio>,
    seen: HashMap<Route, u64>,
    pending: HashMap<u64, Arc<Session>>,
    generation: u64,
    session: u64,
}

#[derive(Default)]
pub struct Hub {
    inner: Mutex<Inner>,
    pub stats: Stats,
    /// Every forwarded message, appended as it passed: what the relay
    /// sees, kept only when a test asks for it.
    pub capture: Option<Mutex<std::fs::File>>,
    pub limits: Limits,
    /// Each source's rate and share, and the pages allowed.
    pub gate: crate::gate::Gate,
}

impl Hub {
    pub fn with_limits(limits: Limits) -> Hub {
        Hub { limits, ..Hub::default() }
    }

    /// The counters, then the gate's source table and connections.
    pub fn stats_line(&self, uptime_s: u64) -> String {
        let g = &self.gate;
        let (cap, n, fe, q) = (crate::gate::MAX_SOURCES, g.connections(), g.front_end_connections(), g.quic_connections());
        let (now, peak, held) = (g.sources(), g.sources_peak(), g.holders());
        format!("{} sources={now} sources_peak={peak} source_cap={cap} source_holders={held} connections={n} front_end_connections={fe} quic_connections={q}", self.stats.line(uptime_s))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Make `route` this studio's; an older registration of it is told
    /// to end.  `None` when the relay holds as many routes as it may.
    pub fn register(&self, route: Route) -> Option<Registration> {
        let mut g = self.lock();
        if !g.studios.contains_key(&route) && g.studios.len() >= self.limits.max_routes {
            return None;
        }
        g.generation += 1;
        let generation = g.generation;
        let (tx, rx) = grpcx_rt::channel(ARRIVALS);
        let replaced = Arc::new(Notify::new());
        let studio = Studio {
            generation,
            arrivals: tx,
            replaced: Arc::clone(&replaced),
            sessions: Arc::new(AtomicUsize::new(0)),
            bucket: Arc::new(Bucket::new(RATE, BURST)),
        };
        match g.studios.insert(route, studio) {
            Some(old) => old.replaced.notify(),
            None => stats::add(&self.stats.studios, 1),
        }
        Some(Registration { generation, arrivals: rx, replaced })
    }

    /// The studio of `generation` left; remember when.  The devices
    /// still waiting for it to join are ended.
    pub fn unregister(&self, route: Route, generation: u64) {
        let mut g = self.lock();
        if g.studios.get(&route).is_none_or(|s| s.generation != generation) {
            return;
        }
        g.studios.remove(&route);
        let waiting: Vec<u64> = g.pending.iter().filter(|(_, s)| s.route == route).map(|(id, _)| *id).collect();
        let waiting: Vec<Arc<Session>> = waiting.into_iter().filter_map(|id| g.pending.remove(&id)).collect();
        stats::sub(&self.stats.studios);
        if g.seen.len() >= SEEN && !g.seen.contains_key(&route) {
            let oldest = g.seen.iter().min_by_key(|(_, t)| **t).map(|(r, _)| *r);
            if let Some(r) = oldest {
                g.seen.remove(&r);
            }
        }
        g.seen.insert(route, unix_now());
        drop(g);
        for s in waiting {
            s.end();
        }
    }

    /// A device asks for `route`: a new session, announced to the
    /// studio.  The device's sending half is in the session before the
    /// studio hears of it, so a join that comes at once finds it.
    pub fn arrive(&self, route: Route, device_tx: Option<StreamTx>) -> Result<Arc<Session>, Refusal> {
        let mut g = self.lock();
        let Some(studio) = g.studios.get(&route) else {
            return Err(Refusal::Offline(g.seen.get(&route).copied()));
        };
        if studio.sessions.load(Ordering::Acquire) >= self.limits.sessions_per_route || g.pending.len() >= self.limits.max_pending {
            return Err(Refusal::Busy);
        }
        let mut token = [0u8; TOKEN_LEN];
        grpcx_crypto::fill_random(&mut token).map_err(|_| Refusal::Busy)?;
        let id = g.session + 1;
        if studio.arrivals.try_send(StudioMsg::Arrive { session: id, token }).is_err() {
            return Err(Refusal::Busy);
        }
        studio.sessions.fetch_add(1, Ordering::AcqRel);
        let s = Arc::new(Session {
            id,
            route,
            token,
            device_tx: Mutex::new(device_tx),
            studio_tx: Mutex::new(None),
            joined: Notify::new(),
            ended: AtomicBool::new(false),
            end_device: Notify::new(),
            end_studio: Notify::new(),
            refused: Mutex::new(None),
            bucket: Arc::clone(&studio.bucket),
            sessions: Arc::clone(&studio.sessions),
        });
        g.session = id;
        g.pending.insert(id, Arc::clone(&s));
        Ok(s)
    }

    /// The studio's `Accept` for `id`: the session, once, if the route
    /// and the token are the ones announced.
    pub fn join(&self, id: u64, route: &[u8], token: &[u8]) -> Option<Arc<Session>> {
        let mut g = self.lock();
        let ok = g.pending.get(&id).is_some_and(|s| s.route[..] == *route && s.token[..] == *token);
        if ok { g.pending.remove(&id) } else { None }
    }

    /// The session was never joined.
    pub fn forget(&self, id: u64) {
        self.lock().pending.remove(&id);
    }

    /// Devices waiting for their studio to join.
    pub fn pending(&self) -> usize {
        self.lock().pending.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_device_reaches_only_a_registered_studio_and_its_last_sighting_is_kept() {
        let hub = Hub::default();
        let r = [1u8; ROUTE_LEN];
        assert_eq!(hub.arrive(r, None).err(), Some(Refusal::Offline(None)));
        let reg = hub.register(r).unwrap();
        let s = hub.arrive(r, None).unwrap();
        let Ok(StudioMsg::Arrive { session, token }) = reg.arrivals.try_recv() else { panic!("no arrival") };
        assert_eq!(session, s.id);
        assert!(hub.join(session, &[2u8; ROUTE_LEN], &token).is_none(), "another route");
        assert!(hub.join(session, &r, &[0u8; TOKEN_LEN]).is_none(), "a wrong token");
        assert!(hub.join(session, &r, &token).is_some());
        assert!(hub.join(session, &r, &token).is_none(), "joined once only");
        hub.unregister(r, reg.generation);
        assert!(matches!(hub.arrive(r, None), Err(Refusal::Offline(Some(_)))));
    }

    #[test]
    fn a_studio_leaving_ends_the_devices_still_waiting_for_it() {
        let hub = Hub::default();
        let r = [5u8; ROUTE_LEN];
        let reg = hub.register(r).unwrap();
        let s = hub.arrive(r, None).unwrap();
        assert_eq!(hub.pending(), 1);
        hub.unregister(r, reg.generation);
        assert_eq!(hub.pending(), 0);
        assert!(s.is_ended());
    }

    #[test]
    fn a_newer_registration_replaces_the_older_which_cannot_unregister_it() {
        let hub = Hub::default();
        let r = [3u8; ROUTE_LEN];
        let old = hub.register(r).unwrap();
        let new = hub.register(r).unwrap();
        assert!(old.replaced.try_take(), "the older one is told");
        hub.unregister(r, old.generation);
        assert!(hub.arrive(r, None).is_ok(), "the newer one still holds the route");
        hub.unregister(r, new.generation);
        assert!(hub.arrive(r, None).is_err());
    }

    #[test]
    fn a_route_holds_eight_sessions_and_a_dropped_one_frees_its_place() {
        let hub = Hub::default();
        let r = [4u8; ROUTE_LEN];
        let reg = hub.register(r).unwrap();
        let mut held = Vec::new();
        for _ in 0..crate::SESSIONS_PER_ROUTE {
            let s = hub.arrive(r, None).unwrap();
            hub.forget(s.id);
            held.push(s);
            let _ = reg.arrivals.try_recv();
        }
        assert_eq!(hub.arrive(r, None).err(), Some(Refusal::Busy));
        held.pop();
        assert!(hub.arrive(r, None).is_ok());
        assert_eq!(hub.pending(), 1);
    }
}
