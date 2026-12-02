//! The soak's other paths, a round every few seconds next to the echo
//! load: a device for a route nobody holds, a burst past a route's
//! session cap at a studio that never joins (some of the burst leave
//! while they wait, the rest wait out the join time), a message over
//! the size cap, and a device that sends without reading and then
//! leaves.  Each round checks how the relay answered.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use grpcx::{Metadata, StatusCode};
use grpcx_crypto::TlsConfig;
use marspot_relay::SESSIONS_PER_ROUTE;
use marspot_relay::wt_client::{DeviceCall, Event};
use marspot_remote::studio_link::StudioLink;
use marspot_remote_proto::relay as rp;

use super::fail;

/// What the rounds saw, for the progress line.
#[derive(Default)]
pub struct Seen {
    pub rounds: AtomicU64,
    pub offline: AtomicU64,
    pub busy: AtomicU64,
    pub not_joined: AtomicU64,
    pub left_waiting: AtomicU64,
    pub cut: AtomicU64,
    pub slow: AtomicU64,
}

impl Seen {
    pub fn line(&self) -> String {
        let g = |c: &AtomicU64| c.load(Ordering::Relaxed);
        format!(
            "edge_rounds={} offline={} busy={} not_joined={} left_waiting={} cut={} slow={}",
            g(&self.rounds),
            g(&self.offline),
            g(&self.busy),
            g(&self.not_joined),
            g(&self.left_waiting),
            g(&self.cut),
            g(&self.slow)
        )
    }
}

pub struct Edges<'a> {
    pub wt: &'a str,
    pub tls: &'a TlsConfig,
    /// The route of the studio that echoes.
    pub echo: &'a str,
    /// The route of a studio that takes arrivals and joins none.
    pub lazy: &'a str,
    pub seen: &'a Seen,
}

fn open(e: &Edges<'_>, route: &str) -> DeviceCall {
    let md = Metadata { headers: vec![(rp::ROUTE.into(), route.as_bytes().to_vec())] };
    DeviceCall::open(e.wt, e.tls, "localhost", rp::SERVICE, rp::DEVICE, &md).unwrap_or_else(|err| fail(format!("edge: open: {err}")))
}

/// The call's end, past any messages; the round fails without one in `within`.
fn end_of(call: &DeviceCall, within: Duration, what: &str) -> grpcx::Status {
    let until = Instant::now() + within;
    loop {
        match call.recv(until.saturating_duration_since(Instant::now())) {
            Ok(Event::End(s)) => return s,
            Ok(Event::Message(_)) => {}
            Err(err) => fail(format!("edge {what}: no end: {err}")),
        }
    }
}

/// A studio that takes every arrival and joins none, for good.
pub fn lazy_studio(link: StudioLink) {
    while let Ok(Some(_)) = link.next_arrival() {}
    fail("the relay ended the lazy studio's call");
}

pub fn run(e: &Edges<'_>, until: Instant) {
    while Instant::now() < until {
        offline(e);
        burst(e);
        oversized(e);
        slow_reader(e);
        e.seen.rounds.fetch_add(1, Ordering::Relaxed);
        std::thread::sleep(Duration::from_secs(5));
    }
}

fn offline(e: &Edges<'_>) {
    let s = end_of(&open(e, &rp::hex(&[0xee; rp::ROUTE_LEN])), Duration::from_secs(30), "offline");
    if s.code != StatusCode::Unavailable || !s.message.starts_with(rp::OFFLINE) {
        fail(format!("edge offline: {:?} {}", s.code, s.message));
    }
    e.seen.offline.fetch_add(1, Ordering::Relaxed);
}

/// One more than the session cap at the lazy studio: one is refused at
/// once; of the rest, half leave while waiting and half wait it out.
fn burst(e: &Edges<'_>) {
    let calls: Vec<DeviceCall> = (0..=SESSIONS_PER_ROUTE).map(|_| open(e, e.lazy)).collect();
    std::thread::sleep(Duration::from_secs(1));
    let mut waiting = Vec::new();
    for call in calls {
        match call.recv(Duration::from_millis(1)) {
            Ok(Event::End(s)) if s.code == StatusCode::ResourceExhausted => {
                e.seen.busy.fetch_add(1, Ordering::Relaxed);
            }
            Ok(Event::End(s)) => fail(format!("edge burst: {:?} {}", s.code, s.message)),
            _ => waiting.push(call),
        }
    }
    if waiting.len() > SESSIONS_PER_ROUTE {
        fail("edge burst: nobody was refused past the session cap");
    }
    let stay = waiting.split_off(waiting.len() / 2);
    for call in waiting {
        call.close();
        e.seen.left_waiting.fetch_add(1, Ordering::Relaxed);
    }
    for call in stay {
        let s = end_of(&call, Duration::from_secs(30), "burst");
        if s.code != StatusCode::Unavailable {
            fail(format!("edge burst: a wait ended {:?} {}", s.code, s.message));
        }
        e.seen.not_joined.fetch_add(1, Ordering::Relaxed);
    }
}

fn oversized(e: &Edges<'_>) {
    let call = open(e, e.echo);
    let _ = call.send(&vec![0x5a; rp::MAX_LINK_MESSAGE + 1]);
    loop {
        match call.recv(Duration::from_secs(30)) {
            Ok(Event::End(_)) => break,
            Ok(Event::Message(m)) if m.len() > rp::MAX_LINK_MESSAGE => fail("edge oversized: the message came back"),
            Ok(Event::Message(_)) => {}
            Err(err) => fail(format!("edge oversized: the call was not cut: {err}")),
        }
    }
    e.seen.cut.fetch_add(1, Ordering::Relaxed);
}

/// Sends 1 MiB in 16 KiB messages to the echo without reading a byte
/// back, waits, and leaves.
fn slow_reader(e: &Edges<'_>) {
    let call = open(e, e.echo);
    for _ in 0..64 {
        if call.send(&[0x33; 16 * 1024]).is_err() {
            break;
        }
    }
    std::thread::sleep(Duration::from_secs(3));
    call.close();
    e.seen.slow.fetch_add(1, Ordering::Relaxed);
}
