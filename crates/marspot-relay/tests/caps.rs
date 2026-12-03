//! The relay's caps and time limits on loopback sockets, with small
//! limits: how many studios it holds, how many devices may wait for a
//! join, how long they wait, what ends a wait early, the cut of a
//! message over the size cap, what one source address may take, and
//! the connections the gate counts.

mod common;

use std::time::{Duration, Instant};

use common::{T, device, dir, end_of, eventually, serve};
use grpcx::StatusCode;
use grpcx_crypto::Ed25519KeyPair;
use marspot_relay::Limits;
use marspot_relay::hub::Hub;
use marspot_relay::wt_client::{Event, Silent};
use marspot_remote::studio_link::{StudioLink, recv_within};
use marspot_remote_proto::relay as rp;

fn relay(name: &str, limits: Limits) -> common::Fixture {
    serve(dir(name), Hub::with_limits(limits))
}

fn studio(r: &common::Fixture) -> StudioLink {
    StudioLink::connect(&r.ws, &Ed25519KeyPair::generate().unwrap(), Duration::from_secs(240)).unwrap()
}

#[test]
fn past_its_studio_cap_the_relay_registers_no_new_route() {
    let r = relay("routes", Limits { max_routes: 1, ..Limits::default() });
    let first = studio(&r);
    let other = StudioLink::connect(&r.ws, &Ed25519KeyPair::generate().unwrap(), Duration::from_secs(240));
    assert!(other.is_err(), "a second route is refused");
    let call = device(&r, &rp::hex(&first.route()));
    assert!(first.next_arrival().unwrap().is_some(), "the first route still works");
    drop(call);
}

#[test]
fn past_the_pending_cap_a_device_is_refused_and_one_that_leaves_gives_its_place_back() {
    let r = relay("pending", Limits { max_pending: 2, ..Limits::default() });
    let link = studio(&r);
    let route = rp::hex(&link.route());
    let waiting = [device(&r, &route), device(&r, &route)];
    eventually("two devices wait", || r.hub.pending() == 2);
    assert_eq!(end_of(&device(&r, &route)).code, StatusCode::ResourceExhausted);
    for call in &waiting {
        call.close();
    }
    eventually("the devices that left hold no place", || r.hub.pending() == 0);
    let again = device(&r, &route);
    eventually("a new device waits", || r.hub.pending() == 1);
    drop(again);
}

#[test]
fn a_device_whose_studio_does_not_join_in_time_is_refused() {
    let r = relay("join", Limits { join_within: Duration::from_secs(1), ..Limits::default() });
    let link = studio(&r);
    let call = device(&r, &rp::hex(&link.route()));
    let s = end_of(&call);
    assert_eq!((s.code, s.message.as_str()), (StatusCode::Unavailable, "your Mac did not answer"));
    assert_eq!(r.hub.pending(), 0);
}

#[test]
fn a_studio_that_leaves_ends_the_devices_waiting_for_it_at_once() {
    let r = relay("leave", Limits::default());
    let link = studio(&r);
    let call = device(&r, &rp::hex(&link.route()));
    eventually("the device waits", || r.hub.pending() == 1);
    let t0 = Instant::now();
    drop(link);
    let s = end_of(&call);
    assert_eq!((s.code, s.message.as_str()), (StatusCode::Unavailable, "your Mac left"));
    assert!(t0.elapsed() < Limits::default().join_within, "ended before the join time ran out");
    assert_eq!(r.hub.pending(), 0);
}

#[test]
fn a_message_over_the_cap_ends_the_session_and_is_not_passed_on() {
    let r = relay("oversized", Limits::default());
    let link = studio(&r);
    let call = device(&r, &rp::hex(&link.route()));
    let (session, token) = link.next_arrival().unwrap().unwrap();
    let (_tx, rx) = link.accept(session, &token).unwrap();
    call.send(b"\x00small").unwrap();
    assert_eq!(recv_within(&rx, T).unwrap().unwrap(), b"\x00small");
    // the send may fail once the relay has cut the call
    let _ = call.send(&vec![0x5a; rp::MAX_LINK_MESSAGE + 1]);
    match recv_within(&rx, T) {
        Ok(None) | Err(_) => {}
        Ok(Some(m)) => panic!("{} bytes passed the cap", m.len()),
    }
    if let Event::Message(m) = call.recv(T).unwrap() {
        panic!("a message after the cut: {} bytes", m.len());
    }
}

#[test]
fn a_device_that_leaves_after_its_first_message_gives_its_place_back_at_once() {
    let r = relay("left-parked", Limits::default());
    let link = studio(&r);
    let call = device(&r, &rp::hex(&link.route()));
    eventually("the device waits", || r.hub.pending() == 1);
    // the studio does not join; the device's first message is parked
    call.send(b"\x00hello").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let t0 = Instant::now();
    call.close();
    eventually("the place is given back", || r.hub.pending() == 0);
    assert!(t0.elapsed() < Limits::default().join_within / 2, "given back at once, not at the join time: {:?}", t0.elapsed());
}

#[test]
fn one_source_takes_only_its_share_of_the_waiting_devices() {
    let r = relay("share", Limits::default());
    // a route holds SESSIONS_PER_ROUTE sessions: the share spans routes
    let links: Vec<_> = (0..3).map(|_| studio(&r)).collect();
    let routes: Vec<_> = links.iter().map(|l| rp::hex(&l.route())).collect();
    let share = marspot_relay::gate::PENDING_PER_SOURCE;
    let waiting: Vec<_> = (0..share).map(|i| device(&r, &routes[i / marspot_relay::SESSIONS_PER_ROUTE])).collect();
    eventually("the source's share waits", || r.hub.pending() == share);
    let s = end_of(&device(&r, &routes[2]));
    assert_eq!((s.code, s.message.as_str()), (StatusCode::ResourceExhausted, "this address holds its share"));
    assert_eq!(r.hub.pending(), share, "the global cap is far off");
    drop(waiting);
    eventually("the share is given back", || r.hub.pending() == 0);
    let again = device(&r, &routes[2]);
    eventually("a new device waits", || r.hub.pending() == 1);
    drop(again);
}

#[test]
fn one_source_opens_thirty_calls_a_minute() {
    let r = relay("rate", Limits::default());
    let nobody = rp::hex(&[9u8; rp::ROUTE_LEN]);
    let per_minute = marspot_relay::gate::CALLS_PER_MINUTE;
    let t0 = Instant::now();
    let mut let_in = 0;
    let refused = loop {
        let s = end_of(&device(&r, &nobody));
        if s.code != StatusCode::Unavailable || let_in > 2 * per_minute as usize {
            break s;
        }
        let_in += 1;
    };
    assert_eq!((refused.code, refused.message.as_str()), (StatusCode::ResourceExhausted, "too many calls from this address"));
    // the bucket refills by half a call a second while the calls are made
    let most = per_minute + t0.elapsed().as_secs_f64() * per_minute / 60.0;
    assert!(let_in >= per_minute as usize && let_in as f64 <= most, "{let_in} calls let in, {most:.1} at most");
}

#[test]
fn every_connection_is_counted_at_the_gate_while_it_is_open() {
    let r = relay("connections", Limits::default());
    assert_eq!(r.hub.gate.connections(), 0);
    let link = studio(&r);
    eventually("the studio's connection is counted", || r.hub.gate.connections() == 1);
    let call = device(&r, &rp::hex(&link.route()));
    eventually("the device's connection is counted", || r.hub.gate.connections() == 2);
    drop(call);
    drop(link);
    eventually("both are counted out", || r.hub.gate.connections() == 0);
    assert_eq!(r.hub.gate.sources(), 1, "loopback, one source for the calls");
    assert_eq!(r.hub.stats.connection_refused.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[test]
fn a_connection_that_never_calls_is_closed_and_counted_out() {
    use std::io::Read;
    let r = relay("silent", Limits { first_call_within: Duration::from_millis(500), ..Limits::default() });
    // a studio's standing call keeps its connection past the deadline
    let link = studio(&r);
    let mut quiet = std::net::TcpStream::connect(&r.ws).unwrap();
    quiet.set_read_timeout(Some(T)).unwrap();
    eventually("both are counted", || r.hub.gate.front_end_connections() == 2);
    assert_eq!(quiet.read(&mut [0u8; 16]).unwrap(), 0, "closed by the relay");
    eventually("the silent one is counted out", || r.hub.gate.front_end_connections() == 1);
    let call = device(&r, &rp::hex(&link.route()));
    assert!(link.next_arrival().unwrap().is_some(), "the studio is still there");
    drop(call);
}

#[test]
fn a_device_connection_that_answers_but_never_calls_is_closed_and_counted_out() {
    let r = relay("silent-quic", Limits { first_call_within: Duration::from_secs(1), ..Limits::default() });
    let link = studio(&r);
    let call = device(&r, &rp::hex(&link.route()));
    let mut quiet = Silent::open(&r.wt, &r.client_tls, "localhost").unwrap();
    let t0 = Instant::now();
    assert_eq!((r.hub.gate.quic_connections(), r.hub.gate.front_end_connections()), (2, 1));
    while !quiet.closed().unwrap() {
        assert!(t0.elapsed() < T, "still open");
    }
    eventually("the silent one is counted out", || r.hub.gate.quic_connections() == 1);
    // well past the deadline of the device that called
    std::thread::sleep(Duration::from_millis(500));
    let (session, token) = link.next_arrival().unwrap().unwrap();
    let (_tx, rx) = link.accept(session, &token).unwrap();
    call.send(b"\x00hi").unwrap();
    assert_eq!(recv_within(&rx, T).unwrap().unwrap(), b"\x00hi", "the one that called is still there");
}

#[test]
fn a_studios_accept_counts_toward_its_call_rate() {
    // three calls a minute: the studio's, a device's and the accept
    let shares = marspot_relay::gate::Shares { calls_per_minute: 3.0, ..Default::default() };
    let mut hub = Hub::default();
    hub.gate = marspot_relay::gate::Gate::new(vec![], shares);
    let r = serve(dir("accept-rate"), hub);
    let link = studio(&r);
    let call = device(&r, &rp::hex(&link.route()));
    let (session, token) = link.next_arrival().unwrap().unwrap();
    let (_tx, rx) = link.accept(session, &token).unwrap();
    call.send(b"\x00hi").unwrap();
    assert_eq!(recv_within(&rx, T).unwrap().unwrap(), b"\x00hi", "the accept was let in");
    let s = end_of(&device(&r, &rp::hex(&link.route())));
    assert_eq!((s.code, s.message.as_str()), (StatusCode::ResourceExhausted, "too many calls from this address"));
}
