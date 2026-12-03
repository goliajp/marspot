//! The studio side reached through a relay on loopback sockets: the
//! remote process's relay loop and admission dialling the relay over
//! TLS to a pinned certificate, a device over WebTransport.  A new
//! device pairs with the pairing string, connects again with its key,
//! and resumes the launch kept on disk; a device whose handshake
//! messages each come in time but not all of them is let go at the
//! deadline from its join.  The shell is not running here; what is
//! tested is the channel.

#[path = "../../marspot-remote/tests/common/mod.rs"]
mod common;

use std::io;
use std::net::{SocketAddr, TcpListener, ToSocketAddrs, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use grpcx::{Metadata, Server};
use grpcx_crypto::EcdsaP256;
use grpcx_crypto::TlsConfig;
use grpcx_crypto::e2e::{AfterHello, DeviceProof, Initiator, InitiatorConfig, InitiatorMode, LaunchTicket, Secret32};
use marspot_relay::hub::Hub;
use marspot_relay::service::Relay;
use marspot_relay::wt_client::DeviceCall;
use marspot_relay_tools::{DeviceSink, DeviceSource};
use marspot_remote::admit::Admission;
use marspot_remote::link::{self, Got, Sink, Source};
use marspot_remote::relay_target::Target;
use marspot_remote::{E2E_VERSIONS, keys, pairing, relay, serve};
use marspot_remote_proto::pairing::Pairing;
use marspot_remote_proto::relay as rp;
use marspot_remote_proto::{Msg, refusal};

const T: Duration = Duration::from_secs(10);

fn cert(dir: &Path) -> (Vec<u8>, Vec<u8>) {
    // the helper makes a key again when macOS's LibreSSL writes it a byte
    // short, which the TLS refuses
    let ok = std::process::Command::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../../bin/_relay-cert.sh")).arg(dir).output().unwrap();
    assert!(ok.status.success(), "no certificate: {}", String::from_utf8_lossy(&ok.stderr));
    let (c, k) = (dir.join("cert.pem"), dir.join("key.pem"));
    (std::fs::read(c).unwrap(), std::fs::read(k).unwrap())
}

/// A relay on one loopback port (UDP for devices, TCP for the studio);
/// the device's TLS config.
fn start_relay(dir: &Path) -> (String, TlsConfig) {
    let (c, k) = cert(dir);
    let mut tls = TlsConfig::server_from_pem(&c, &k).unwrap();
    let mut ws_tls = tls.clone();
    tls.set_alpn(&[b"h3"]);
    ws_tls.set_alpn(&[b"http/1.1"]);
    let mut client = TlsConfig::client();
    client.add_root_cert(&grpcx_crypto::pem::certificates(&c).unwrap()[0]).unwrap();
    client.set_alpn(&[b"h3"]);
    let mut server = Server::new();
    server.register_streaming(Box::new(Relay(Arc::new(Hub::default()))));
    for _ in 0..5 {
        if let Some(addr) = serve_relay(&server, &tls, &ws_tls) {
            return (addr, client);
        }
    }
    panic!("no loopback port the relay could hold");
}

/// `server` on a port free for UDP on 127.0.0.1 and for TCP on every
/// address `localhost` names, its address for devices; `None` when a
/// listener could not bind (another process took the port).  The
/// studio dials `localhost`, which names ::1 before 127.0.0.1 on macOS
/// and takes the first address that accepts: listening on 127.0.0.1
/// alone, another process listening on the IPv6 wildcard at the same
/// port would get the studio's connection.
fn serve_relay(server: &Server, tls: &TlsConfig, ws_tls: &TlsConfig) -> Option<String> {
    let u = UdpSocket::bind("127.0.0.1:0").unwrap();
    let port = u.local_addr().unwrap().port();
    drop(u);
    let names: Vec<SocketAddr> = ("localhost", port).to_socket_addrs().unwrap().collect();
    if names.iter().any(|a| TcpListener::bind(a).is_err()) {
        return None;
    }
    let stop: &'static AtomicBool = Box::leak(Box::new(AtomicBool::new(false)));
    let mut listeners = Vec::new();
    for a in names {
        let (s, t) = (server.clone(), ws_tls.clone());
        listeners.push(std::thread::spawn(move || s.listen_ws_mux_tls_until(&a.to_string(), &t, stop)));
    }
    let (s, t, addr) = (server.clone(), tls.clone(), format!("127.0.0.1:{port}"));
    let a = addr.clone();
    listeners.push(std::thread::spawn(move || s.listen_wt_until(&a, &t, stop)));
    std::thread::sleep(Duration::from_millis(200));
    // a listener ends before `stop` only when it could not bind
    if listeners.iter().any(|l| l.is_finished()) {
        stop.store(true, Ordering::Release);
        return None;
    }
    Some(addr)
}

/// The studio side as the remote process runs it, dialling the relay
/// at `relay_addr` over TLS, its certificate pinned; a joined device's
/// handshake has `within`.
fn start_studio(dir: &Path, relay_addr: &str, within: Duration) {
    let seed = *keys::identity(dir).unwrap().seed();
    let admission = Arc::new(Admission::new(dir.to_path_buf(), seed));
    let port = relay_addr.rsplit_once(':').unwrap().1;
    let target = Target::parse(&format!("wss://localhost:{port}")).unwrap();
    let tls = target.tls(Some(&dir.join("cert.pem"))).unwrap();
    let dial = relay::Dial { target, tls, dir: dir.to_path_buf(), route_key: keys::route_key(&seed).unwrap(), handshake_within: within, write_within: T };
    let control: PathBuf = dir.join("no-shell.sock");
    std::thread::spawn(move || {
        relay::run(&dial, move |mut r, mut w| {
            let Ok(a) = admission.admit(&mut r, &mut w, Instant::now() + within) else {
                return;
            };
            let (inp, out) = link::split(r, w, a.session).unwrap();
            serve::run(&serve::Device { control: control.clone(), epoch: 1, name: a.name, heartbeat: Duration::from_secs(20), answer_within: T }, inp, out);
        })
    });
    for _ in 0..100 {
        if std::fs::read_to_string(dir.join("relay.state")).is_ok_and(|s| s.starts_with("registered")) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("the studio never registered with the relay");
}

/// Connect as a device in `mode`, say hello, ask for the panes and see
/// the (encrypted) refusal; the launch ticket.
fn visit(p: &Pairing, tls: &TlsConfig, mode: InitiatorMode, pkcs8: &[u8]) -> LaunchTicket {
    let md = Metadata { headers: vec![(rp::ROUTE.into(), rp::hex(&p.route).into_bytes())] };
    let call = DeviceCall::open(&p.relay, tls, "localhost", rp::SERVICE, rp::DEVICE, &md).unwrap();
    let (mut r, mut w) = (DeviceSource { rx: call.rx, timeout: T }, DeviceSink(call.tx));
    let cfg = InitiatorConfig { responder_identity: p.identity, versions: E2E_VERSIONS, mode };
    let done =
        link::initiate(&mut r, &mut w, cfg, |c| EcdsaP256::sign_der(pkcs8, c).map(DeviceProof::Der).map_err(|e| io::Error::other(format!("{e:?}")))).unwrap();
    let ticket = done.launch.copy();
    let (mut inp, mut out) = link::split(r, w, done.session).unwrap();
    common::send(&mut out, &Msg::Hello { min_compat: 1, current: 1 });
    assert!(matches!(common::next(&mut inp, &mut out), Msg::Hello { .. }));
    common::send(&mut out, &Msg::Subscribe { coll: marspot_remote_proto::Coll::Panes, session: String::new(), cursor: None });
    let Msg::Refused { code, .. } = common::next(&mut inp, &mut out) else { panic!("no refusal") };
    assert_eq!(code, refusal::BAD_REQUEST, "the shell is not running here");
    out.close();
    ticket
}

#[test]
fn a_device_pairs_through_the_relay_connects_again_and_resumes_after_a_restart() {
    let d = common::dir("relay");
    let (addr, tls) = start_relay(&d);
    start_studio(&d, &addr, T);
    let p = Pairing::decode(&pairing::offer(&d, &addr).unwrap()).unwrap();
    let pkcs8 = EcdsaP256::generate_pkcs8().unwrap();
    let public = EcdsaP256::public_key_of(&pkcs8).unwrap();
    let pair = InitiatorMode::Pair { device_id: vec![7, 7], device_public: public, pairing_key: Secret32::from_bytes(p.key) };
    visit(&p, &tls, pair, &pkcs8);
    let table = std::fs::read_to_string(d.join("devices.tsv")).unwrap();
    assert!(table.starts_with(&format!("0707\t{}\tsig\t", keys::hex(&public))), "{table}");
    assert_eq!(pairing::open_offer(&d), None, "the offer closed with its pairing");
    let again = InitiatorMode::Pair { device_id: vec![8], device_public: public, pairing_key: Secret32::from_bytes(p.key) };
    let md = Metadata { headers: vec![(rp::ROUTE.into(), rp::hex(&p.route).into_bytes())] };
    let call = DeviceCall::open(&p.relay, &tls, "localhost", rp::SERVICE, rp::DEVICE, &md).unwrap();
    let (mut r, mut w) = (DeviceSource { rx: call.rx, timeout: T }, DeviceSink(call.tx));
    let cfg = InitiatorConfig { responder_identity: p.identity, versions: E2E_VERSIONS, mode: again };
    let refused = link::initiate(&mut r, &mut w, cfg, |_| Err(io::Error::other("not asked"))).err().map(|e| e.to_string());
    assert_eq!(refused.as_deref(), Some("studio refused: pairing-closed"), "a used offer pairs nobody, and the device is told why");
    let ticket = visit(&p, &tls, InitiatorMode::Full { device_id: vec![7, 7] }, &pkcs8);
    // every handshake reads the launches from disk, as a restarted
    // process does: the one kept resumes without the device key
    visit(&p, &tls, InitiatorMode::Resume(ticket), &[]);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_relayed_handshake_with_each_message_in_time_ends_at_the_deadline_from_its_join() {
    let within = Duration::from_secs(3);
    let d = common::dir("relay-deadline");
    let (_, identity, pkcs8) = common::paired(&d);
    let (addr, tls) = start_relay(&d);
    start_studio(&d, &addr, within);
    let p = Pairing::decode(&pairing::offer(&d, &addr).unwrap()).unwrap();
    let md = Metadata { headers: vec![(rp::ROUTE.into(), rp::hex(&p.route).into_bytes())] };
    let at = Instant::now();
    let call = DeviceCall::open(&p.relay, &tls, "localhost", rp::SERVICE, rp::DEVICE, &md).unwrap();
    let (mut r, mut w) = (DeviceSource { rx: call.rx, timeout: T }, DeviceSink(call.tx));
    let cfg = InitiatorConfig { responder_identity: identity, versions: E2E_VERSIONS, mode: InitiatorMode::Full { device_id: vec![10, 11] } };
    let (state, msg1) = Initiator::start(cfg).unwrap();
    // two thirds of the time before each message: each is in time, both are not
    let gap = within * 2 / 3;
    std::thread::sleep(gap);
    w.send(&msg1).unwrap();
    let Got::Message(msg2) = r.recv().unwrap() else { panic!("no message 2") };
    let AfterHello::NeedProof(proof) = state.on_hello(&msg2).unwrap() else { panic!("no challenge") };
    r.set_timeout(Some(gap)).unwrap();
    let ended = match r.recv() {
        Ok(Got::Closed) => Some(at.elapsed()),
        Err(e) if e.kind() != io::ErrorKind::TimedOut => Some(at.elapsed()),
        _ => None,
    };
    if ended.is_none() {
        // the studio still waits: message 3 comes in time for one read
        let sig = EcdsaP256::sign_der(&pkcs8, proof.challenge()).unwrap();
        let done = proof.finish(DeviceProof::Der(sig)).unwrap();
        let _ = w.send(&done.msg3);
    }
    let took = ended.expect("the studio held the handshake past its deadline");
    assert!(took >= within - Duration::from_millis(300) && took < within + Duration::from_secs(1), "{took:?}");
    let _ = std::fs::remove_dir_all(&d);
}
