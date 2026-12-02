//! The relay on loopback sockets: a studio over the WebSocket mux, devices
//! over WebTransport, the way they meet, what passes and how either
//! side's end reaches the other.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{T, device, end_of, relay};
use grpcx::{Metadata, StatusCode};
use grpcx_crypto::Ed25519KeyPair;
use marspot_relay::wt_client::Event;
use marspot_remote::studio_link::{StudioLink, method, recv_within, send_within};
use marspot_remote_proto::relay::{self as rp, StudioMsg};

#[test]
fn a_device_for_a_route_nobody_holds_hears_the_studio_is_offline() {
    let r = relay("offline", false);
    let s = end_of(&device(&r, &rp::hex(&[9u8; 16])));
    assert_eq!((s.code, s.message.as_str()), (StatusCode::Unavailable, rp::OFFLINE));
}

#[test]
fn a_device_and_its_studio_exchange_messages_unchanged_until_one_leaves() {
    let r = relay("pass", true);
    let key = Ed25519KeyPair::generate().unwrap();
    let link = Arc::new(StudioLink::connect(&r.ws, &key, Duration::from_secs(240)).unwrap());
    let route = rp::hex(&link.route());
    let call = device(&r, &route);
    let (session, token) = link.next_arrival().unwrap().unwrap();
    let (tx, rx) = link.accept(session, &token).unwrap();
    call.send(b"\x00from the device").unwrap();
    assert_eq!(recv_within(&rx, T).unwrap().unwrap(), b"\x00from the device");
    send_within(&tx, b"\x00from the studio", T).unwrap();
    assert!(matches!(call.recv(T).unwrap(), Event::Message(m) if m == b"\x00from the studio"));
    let big = vec![0x5a; 300 * 1024];
    call.send(&big).unwrap();
    assert_eq!(recv_within(&rx, T).unwrap().unwrap(), big, "past the burst, still whole");
    let seen = std::fs::read(r.dir.join("capture")).unwrap();
    assert_eq!(seen.len(), 2 * 16 + big.len(), "the capture holds exactly what passed");
    call.close();
    assert_eq!(recv_within(&rx, T).unwrap(), None, "the device's end reaches the studio");
    drop(link);
    let mut last_seen = String::new();
    for _ in 0..50 {
        last_seen = end_of(&device(&r, &route)).message;
        if last_seen.contains("last seen") {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(last_seen.starts_with(rp::OFFLINE) && last_seen.contains("last seen"), "{last_seen}");
}

#[test]
fn the_studio_ending_a_session_ends_the_device_call() {
    let r = relay("studio-ends", false);
    let key = Ed25519KeyPair::generate().unwrap();
    let link = StudioLink::connect(&r.ws, &key, Duration::from_secs(240)).unwrap();
    let call = device(&r, &rp::hex(&link.route()));
    let (session, token) = link.next_arrival().unwrap().unwrap();
    let (tx, rx) = link.accept(session, &token).unwrap();
    // the join is on the wire once something crossed it
    send_within(&tx, b"\x00joined", T).unwrap();
    assert!(matches!(call.recv(T).unwrap(), Event::Message(m) if m == b"\x00joined"));
    tx.close();
    drop((tx, rx));
    assert_eq!(end_of(&call).code, StatusCode::Ok);
}

#[test]
fn a_studio_refusal_ends_the_device_call_with_its_reason_and_is_not_forwarded() {
    let r = relay("refused", false);
    let key = Ed25519KeyPair::generate().unwrap();
    let link = StudioLink::connect(&r.ws, &key, Duration::from_secs(240)).unwrap();
    let call = device(&r, &rp::hex(&link.route()));
    let (session, token) = link.next_arrival().unwrap().unwrap();
    let (tx, _rx) = link.accept(session, &token).unwrap();
    send_within(&tx, b"\x00joined", T).unwrap();
    assert!(matches!(call.recv(T).unwrap(), Event::Message(m) if m == b"\x00joined"));
    let mut refusal = vec![rp::LINK_REFUSED];
    refusal.extend_from_slice(rp::Refusal::OtherKey.code().as_bytes());
    send_within(&tx, &refusal, T).unwrap();
    match call.recv(T).unwrap() {
        Event::End(s) => assert_eq!((s.code, s.message), (StatusCode::PermissionDenied, "studio refused: device-other-key".to_string())),
        Event::Message(m) => panic!("the refusal was forwarded: {m:?}"),
    }
}

#[test]
fn a_route_needs_its_key_and_a_newer_registration_replaces_the_older() {
    let r = relay("register", false);
    let key = Ed25519KeyPair::generate().unwrap();
    let other = Ed25519KeyPair::generate().unwrap();
    // a route claimed with a key it is not derived from
    let ch = grpcx::StreamChannel::connect_ws_mux(&r.ws, "t", None).unwrap();
    let route = marspot_relay::route_of(&key.public_key());
    let md = Metadata { headers: vec![(rp::ROUTE.into(), rp::hex(&route).into_bytes()), (rp::ROUTE_KEY.into(), rp::hex(&other.public_key()).into_bytes())] };
    let (tx, rx) = ch.open(&method(rp::STUDIO), &md).unwrap();
    let Some(StudioMsg::Challenge(c)) = StudioMsg::decode(&recv_within(&rx, T).unwrap().unwrap()) else { panic!("no challenge") };
    send_within(&tx, &StudioMsg::Proof(other.sign(&rp::registration(&route, &c))).encode(), T).unwrap();
    assert!(recv_within(&rx, T).is_err(), "the claim is refused");
    let old = StudioLink::connect(&r.ws, &key, Duration::from_secs(240)).unwrap();
    let new = StudioLink::connect(&r.ws, &key, Duration::from_secs(240)).unwrap();
    assert!(old.next_arrival().map_or(true, |a| a.is_none()), "the older standing call ends");
    let call = device(&r, &rp::hex(&route));
    assert!(new.next_arrival().unwrap().is_some(), "devices reach the newer one");
    drop(call);
    assert_eq!(r.hub.stats.bad_registrations.load(std::sync::atomic::Ordering::Relaxed), 1);
}

#[test]
fn the_studio_and_the_relay_derive_the_same_route_id() {
    for _ in 0..8 {
        let k = Ed25519KeyPair::generate().unwrap().public_key();
        assert_eq!(marspot_relay::route_of(&k), marspot_remote::studio_link::route_of(&k));
    }
    // a fixed vector, so the derivation cannot drift on both sides at once
    assert_eq!(rp::hex(&marspot_relay::route_of(&[7u8; 32])), "c87e0346e82493e5317e49452f8422ed");
}
