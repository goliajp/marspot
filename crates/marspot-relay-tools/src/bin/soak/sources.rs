//! Many sources next to the echo load: device calls from ever new
//! loopback addresses (127.1.0.0 and up, which Linux answers on without
//! any setup), each for a route nobody holds, so the relay's source
//! table fills to its hard cap and keeps dropping the sources that hold
//! nothing.  Twice the cap's worth of addresses are cycled, so every
//! pass brings sources the table has dropped.  Each call must hear that
//! the studio is offline: a refusal for the table being full would mean
//! the drop did not happen.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use grpcx::{Metadata, StatusCode};
use grpcx_crypto::TlsConfig;
use marspot_relay::gate::MAX_SOURCES;
use marspot_relay::wt_client::{DeviceCall, Event};
use marspot_remote_proto::relay as rp;

use super::fail;

const ADDRESSES: u32 = 2 * MAX_SOURCES as u32;

/// The `n`th source address, 127.1.0.0 onward.
fn address(n: u32) -> String {
    let a = 0x7f01_0000 + n % ADDRESSES;
    format!("{}:0", std::net::Ipv4Addr::from(a))
}

/// Calls in flight at once: one call takes about a tenth of a second
/// (its QUIC and TLS handshake, then the answer), so one lane makes
/// about ten a second.
const LANES: u32 = 8;

/// Make `per_second` calls a second, each from the next address, until
/// `until`; `calls` counts them.
pub fn run(wt: &str, tls: &TlsConfig, per_second: u32, until: Instant, calls: &AtomicU64) {
    std::thread::scope(|s| {
        for lane in 0..LANES {
            s.spawn(move || run_lane(wt, tls, lane, per_second, until, calls));
        }
    });
}

/// One lane: addresses `lane`, `lane + LANES`, ..., at its part of the
/// rate.
fn run_lane(wt: &str, tls: &TlsConfig, lane: u32, per_second: u32, until: Instant, calls: &AtomicU64) {
    let md = Metadata { headers: vec![(rp::ROUTE.into(), rp::hex(&[7u8; rp::ROUTE_LEN]).into_bytes())] };
    let gap = Duration::from_secs(1) * LANES / per_second;
    let mut next = Instant::now() + gap * lane / LANES;
    let mut n = lane;
    while Instant::now() < until {
        let call = DeviceCall::open_from(&address(n), wt, tls, "localhost", rp::SERVICE, rp::DEVICE, &md)
            .unwrap_or_else(|e| fail(format!("source {}: open: {e}", address(n))));
        let end = loop {
            match call.recv(Duration::from_secs(30)) {
                Ok(Event::End(s)) => break s,
                Ok(Event::Message(_)) => {}
                Err(e) => fail(format!("source {}: no end: {e}", address(n))),
            }
        };
        if end.code != StatusCode::Unavailable {
            fail(format!("source {}: {:?} {}", address(n), end.code, end.message));
        }
        drop(call);
        calls.fetch_add(1, Ordering::Relaxed);
        n = n.wrapping_add(LANES);
        next += gap;
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
}
