//! marspot-relay: the meeting point of a studio and its remote devices.
//!
//! A studio holds one standing call (`Studio`) for its route id, proved
//! with the route key the id is derived from; a device asks for the
//! route (`Device`); the relay tells the studio, the studio joins with
//! an `Accept` call, and from then on the two calls' messages are
//! forwarded one for one in each direction.  The messages are the
//! end-to-end handshake and its sealed records: the relay sees neither
//! identity nor any content.  Nothing is kept on disk and nothing is
//! buffered for a party that is not there; a restart drops every call
//! and both sides connect again.  The calls and their messages are
//! written down in `marspot_remote_proto::relay`.
//!
//! `hub` holds who is online and the sessions being joined, `service`
//! is the grpcx service, `gate` what one source address may take and
//! which pages may connect, `bucket` the per-route rate limit, `stats` the
//! counters, `wt_client` a device's side of WebTransport for tests and
//! the soak.  The studio's side of the calls is in marspot-remote
//! (`studio_link`), which derives route ids the same way.

pub mod bucket;
pub mod gate;
pub mod hub;
pub mod service;
pub mod stats;
pub mod wt_client;

use std::time::Duration;

use grpcx_crypto::{Hash, Sha256};
pub use marspot_remote_proto::relay::ROUTE_LEN;

/// Device sessions one route holds at once.
pub const SESSIONS_PER_ROUTE: usize = 8;
/// Studios online at once.
pub const MAX_ROUTES: usize = 4096;
/// Devices waiting for their studio to join, all routes together.
pub const MAX_PENDING: usize = 256;
/// How long a device waits for its studio to join; a call not joined
/// by then ends.  It also bounds a studio's registration.
pub const JOIN_WITHIN: Duration = Duration::from_secs(10);
/// What one route may move per second, both directions together; past
/// it the relay reads more slowly, which the senders feel as flow
/// control.
pub const RATE: f64 = 1024.0 * 1024.0;
/// What a route may move at once before the rate applies.
pub const BURST: f64 = 256.0 * 1024.0;
/// Routes whose last-seen time is kept after their studio left.
pub const SEEN: usize = 4096;
/// Arrivals queued for one studio's call.
pub const ARRIVALS: usize = 16;
/// How long a studio's standing connection may stay without a byte
/// before the relay drops it: the studio pings every four minutes.
pub const STUDIO_IDLE: Duration = Duration::from_secs(600);

/// How long a connection may stay without starting a call, its
/// handshakes included: a studio registers and a device calls as soon
/// as it is connected.
pub const FIRST_CALL_WITHIN: Duration = Duration::from_secs(10);

/// The caps and the time limits the relay works to: the constants above,
/// smaller in tests.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_routes: usize,
    pub max_pending: usize,
    pub sessions_per_route: usize,
    pub join_within: Duration,
    pub first_call_within: Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_routes: MAX_ROUTES,
            max_pending: MAX_PENDING,
            sessions_per_route: SESSIONS_PER_ROUTE,
            join_within: JOIN_WITHIN,
            first_call_within: FIRST_CALL_WITHIN,
        }
    }
}

/// The route id of `route_key`: the first 16 bytes of a labelled
/// SHA-256, so a studio can prove a route is its own without showing
/// its identity.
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

pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}
