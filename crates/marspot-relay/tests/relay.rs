//! The relay on loopback sockets: a studio over the WebSocket mux, devices
//! over WebTransport, the way they meet, what passes and how either
//! side's end reaches the other.  The certificate is made by openssl.

use std::net::{TcpListener, UdpSocket};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use grpcx::{Metadata, Server, StatusCode};
use grpcx_crypto::{Ed25519KeyPair, TlsConfig};
use marspot_relay::hub::Hub;
use marspot_relay::service::Relay;
use marspot_relay::studio::{StudioLink, method, recv_within, send_within};
use marspot_relay::wt_client::{DeviceCall, Event};
use marspot_remote_proto::relay::{self as rp, StudioMsg};

const T: Duration = Duration::from_secs(10);

struct Fixture {
    wt: String,
    ws: String,
    client_tls: TlsConfig,
    hub: Arc<Hub>,
    stop: Arc<AtomicBool>,
    dir: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn cert(dir: &std::path::Path) -> (Vec<u8>, Vec<u8>) {
    let (c, k) = (dir.join("c.pem"), dir.join("k.pem"));
    let ok = std::process::Command::new("openssl")
        .args(["req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "30", "-subj", "/CN=localhost"])
        .args(["-addext", "subjectAltName=DNS:localhost", "-addext", "basicConstraints=critical,CA:FALSE", "-keyout"])
        .arg(&k)
        .arg("-out")
        .arg(&c)
        .output()
        .unwrap();
    assert!(ok.status.success(), "openssl: {}", String::from_utf8_lossy(&ok.stderr));
    (std::fs::read(c).unwrap(), std::fs::read(k).unwrap())
}

fn free_port() -> u16 {
    let u = UdpSocket::bind("127.0.0.1:0").unwrap();
    let p = u.local_addr().unwrap().port();
    // the same number free for TCP too, for the mux listener next to it
    drop(TcpListener::bind(("127.0.0.1", p)).unwrap());
    p
}

fn relay(name: &str, capture: bool) -> Fixture {
    let dir = std::env::temp_dir().join(format!("marspot-relay-t-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (c, k) = cert(&dir);
    let mut tls = TlsConfig::server_from_pem(&c, &k).unwrap();
    tls.set_alpn(&[b"h3"]);
    let mut client_tls = TlsConfig::client();
    client_tls.add_root_cert(&grpcx_crypto::pem::certificates(&c).unwrap()[0]).unwrap();
    client_tls.set_alpn(&[b"h3"]);
    let mut hub = Hub::default();
    if capture {
        hub.capture = Some(std::sync::Mutex::new(std::fs::File::create(dir.join("capture")).unwrap()));
    }
    let hub = Arc::new(hub);
    let mut server = Server::new();
    server.register_streaming(Box::new(Relay(Arc::clone(&hub))));
    let p = free_port();
    let (wt, ws) = (format!("127.0.0.1:{p}"), format!("127.0.0.1:{p}"));
    let stop = Arc::new(AtomicBool::new(false));
    let (s1, st1, a1) = (server.clone(), Arc::clone(&stop), ws.clone());
    std::thread::spawn(move || s1.listen_ws_mux_until(&a1, &st1));
    let (st2, a2) = (Arc::clone(&stop), wt.clone());
    std::thread::spawn(move || server.listen_wt_until(&a2, &tls, &st2));
    std::thread::sleep(Duration::from_millis(200));
    Fixture { wt, ws, client_tls, hub, stop, dir }
}

fn device(r: &Fixture, route: &str) -> DeviceCall {
    let md = Metadata { headers: vec![(rp::ROUTE.into(), route.as_bytes().to_vec())] };
    DeviceCall::open(&r.wt, &r.client_tls, "localhost", rp::SERVICE, rp::DEVICE, &md).unwrap()
}

fn end_of(call: &DeviceCall) -> grpcx::Status {
    loop {
        match call.recv(T).unwrap() {
            Event::End(s) => return s,
            Event::Message(_) => {}
        }
    }
}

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
