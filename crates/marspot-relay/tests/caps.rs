//! The relay's caps and time limits on loopback sockets, with small
//! limits: how many studios it holds, how many devices may wait for a
//! join, how long they wait, what ends a wait early, and the cut of a
//! message over the size cap.

mod common;

use std::time::{Duration, Instant};

use common::{T, device, dir, end_of, eventually, serve};
use grpcx::StatusCode;
use grpcx_crypto::Ed25519KeyPair;
use marspot_relay::Limits;
use marspot_relay::hub::Hub;
use marspot_relay::wt_client::Event;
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
    assert_eq!((s.code, s.message.as_str()), (StatusCode::Unavailable, "the studio did not answer"));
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
    assert_eq!((s.code, s.message.as_str()), (StatusCode::Unavailable, "the studio left"));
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
