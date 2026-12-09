//! What an unauthenticated peer can hold: a refused peer's linger ends
//! `LINGER` after it starts however much the peer sends, and never past
//! the handshake's deadline; the process takes `MAX_UNAUTHENTICATED`
//! peers in their handshake at once, closes any more at once, and lets
//! each go at `HANDSHAKE_WITHIN` from its accept even when it trickles
//! bytes, before the upgrade or after it, which a time per read would
//! not; a pairing waits for another's turn only until its own deadline.

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::accept_opts;
use grpcx_crypto::EcdsaP256;
use grpcx_crypto::e2e::{Initiator, InitiatorConfig, InitiatorMode, Secret32};
use marspot_remote::admit::{Admission, LINGER, linger};
use marspot_remote::{E2E_VERSIONS, HANDSHAKE_WITHIN, MAX_UNAUTHENTICATED, keys, pairing, ws};
use marspot_remote_proto::pairing::Pairing;

/// A studio-side reader over loopback whose device sends a message
/// every `every` (or nothing) for 3 s or five messages, whichever is
/// longer, as a peer that will not let go would.
fn peer(deadline: Instant, every: Option<Duration>) -> (ws::Reader, ws::Writer, std::thread::JoinHandle<()>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    let t = std::thread::spawn(move || {
        let (_r, mut w) = ws::connect(&addr, "/").unwrap();
        let at = Instant::now();
        let lasts = every.map_or(Duration::ZERO, |e| e * 5).max(Duration::from_secs(3));
        while at.elapsed() < lasts {
            if every.is_some() && w.send(b"x").is_err() {
                return;
            }
            std::thread::sleep(every.unwrap_or(Duration::from_millis(100)));
        }
    });
    let (s, _) = l.accept().unwrap();
    let (r, w) = ws::accept(s, &ws::Accept { deadline, ..accept_opts(&[]) }).unwrap();
    (r, w, t)
}

fn lingered(deadline: Instant, every: Option<Duration>) -> Duration {
    let (mut r, w, t) = peer(deadline, every);
    let at = Instant::now();
    linger(&mut r);
    let took = at.elapsed();
    drop((r, w));
    t.join().unwrap();
    took
}

#[test]
fn a_linger_ends_at_its_cap_or_the_handshake_deadline_however_the_peer_sends() {
    let far = || Instant::now() + Duration::from_secs(30);
    // a message every 1350 ms: each read is well within the cap, so a cap
    // per read would hold the carrier for four of them, the first at once
    // and three intervals after, about 4 s
    let took = lingered(far(), Some(Duration::from_millis(1350)));
    assert!(took >= LINGER - Duration::from_millis(50) && took < LINGER + Duration::from_secs(1), "{took:?}");
    // a fast peer reaches the cap on reads first, some 200 ms in
    let took = lingered(far(), Some(Duration::from_millis(50)));
    assert!(took < Duration::from_millis(1200), "{took:?}");
    // the handshake's deadline comes first: a linger does not extend it
    // (the margin stays under LINGER, so the cap cannot be what ended it)
    let took = lingered(Instant::now() + Duration::from_millis(400), None);
    assert!(took < Duration::from_millis(1400), "{took:?}");
}

struct Remote(Child);

impl Drop for Remote {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The process listening on loopback; where it listens.
fn remote(d: &std::path::Path) -> (Remote, String) {
    let child = Command::new(env!("CARGO_BIN_EXE_marspot-remote"))
        .args(["--dir", d.to_str().unwrap(), "--control", d.join("no-shell.sock").to_str().unwrap(), "--listen", "127.0.0.1:0"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let proc = Remote(child);
    let at = Instant::now();
    while at.elapsed() < Duration::from_secs(10) {
        // the file is there before its line is
        if let Some(at) = std::fs::read_to_string(d.join("listen")).ok().as_deref().and_then(|s| s.strip_suffix('\n')) {
            return (proc, at.to_string());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the process never listened");
}

/// Whether the process ended the connection within `within`.
fn ended_within(c: &mut TcpStream, within: Duration) -> bool {
    // macOS refuses socket options with EINVAL once the socket is shut
    // both ways, so a refusal here means the connection was already ended
    if c.set_read_timeout(Some(within)).is_err() {
        return true;
    }
    let mut b = [0u8; 64];
    loop {
        match c.read(&mut b) {
            Ok(0) => return true,
            Ok(_) => {}
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return false,
            Err(_) => return true,
        }
    }
}

#[test]
fn only_a_few_peers_are_in_their_handshake_and_each_is_let_go_at_one_deadline() {
    let d = common::dir("bounds");
    let (_proc, addr) = remote(&d);
    let at = Instant::now();
    let mut held: Vec<TcpStream> = (0..MAX_UNAUTHENTICATED).map(|_| TcpStream::connect(&addr).unwrap()).collect();
    // each sends a byte of an upgrade request every 500 ms: a read never
    // waits long, so only a deadline for the whole handshake ends them
    let trickle: Vec<TcpStream> = held.iter().map(|c| c.try_clone().unwrap()).collect();
    let stop = Arc::new(AtomicBool::new(false));
    let halt = Arc::clone(&stop);
    let t = std::thread::spawn(move || {
        let mut trickle = trickle;
        while !halt.load(Ordering::Relaxed) {
            for c in &mut trickle {
                let _ = c.write_all(b"G");
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    });
    std::thread::sleep(Duration::from_millis(300));
    let mut extra = TcpStream::connect(&addr).unwrap();
    assert!(ended_within(&mut extra, Duration::from_secs(2)), "a peer past {MAX_UNAUTHENTICATED} in their handshake was taken");
    for c in &mut held {
        assert!(!ended_within(c, Duration::from_millis(50)), "a peer in its handshake was let go early");
    }
    for c in &mut held {
        let left = (at + HANDSHAKE_WITHIN + Duration::from_secs(2)).saturating_duration_since(Instant::now());
        assert!(ended_within(c, left), "a trickling peer was held past its deadline");
    }
    assert!(at.elapsed() >= HANDSHAKE_WITHIN - Duration::from_millis(500), "let go before the deadline: {:?}", at.elapsed());
    stop.store(true, Ordering::Relaxed);
    // their places are free again
    let mut next = TcpStream::connect(&addr).unwrap();
    assert!(!ended_within(&mut next, Duration::from_millis(500)), "a place was not given back");
    drop(next);
    t.join().unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

/// A raw connection to `addr`, upgraded as a device would.
fn upgraded(addr: &str) -> TcpStream {
    let mut c = TcpStream::connect(addr).unwrap();
    let hs = grpcx_ws::Handshake { request_key: "dGhlIHNhbXBsZSBub25jZQ==".into(), ..grpcx_ws::Handshake::default() };
    c.write_all(grpcx_ws::perform_client_handshake_request(addr, "/", &hs).as_bytes()).unwrap();
    let mut head = Vec::new();
    let mut b = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        c.read_exact(&mut b).unwrap();
        head.push(b[0]);
    }
    assert!(head.starts_with(b"HTTP/1.1 101"), "{}", String::from_utf8_lossy(&head));
    c
}

/// A client frame, masked with zeroes.
fn frame(fin: bool, opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut f = vec![u8::from(fin) << 7 | opcode, 0x80 | payload.len() as u8, 0, 0, 0, 0];
    f.extend_from_slice(payload);
    f
}

#[test]
fn a_peer_that_trickles_its_handshake_message_after_the_upgrade_is_let_go_at_the_deadline() {
    let d = common::dir("drip");
    let (_proc, addr) = remote(&d);
    let at = Instant::now();
    let mut c = upgraded(&addr);
    // message 1 of a pairing, begun and never ended: a piece of it every
    // 500 ms, so a read never waits long
    c.write_all(&frame(false, 2, &[0, 0, 0, 0, 0, 1])).unwrap();
    let mut drip = c.try_clone().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let halt = Arc::clone(&stop);
    let t = std::thread::spawn(move || {
        while !halt.load(Ordering::Relaxed) && drip.write_all(&frame(false, 0, &[0])).is_ok() {
            std::thread::sleep(Duration::from_millis(500));
        }
    });
    assert!(ended_within(&mut c, HANDSHAKE_WITHIN + Duration::from_secs(1)), "a trickling peer was held past its deadline");
    let took = at.elapsed();
    stop.store(true, Ordering::Relaxed);
    t.join().unwrap();
    assert!(took >= HANDSHAKE_WITHIN - Duration::from_millis(500), "let go before the deadline: {took:?}");
    let _ = std::fs::remove_dir_all(&d);
}

/// A loopback WebSocket: the studio's halves, its reads ending at
/// `deadline`, and the device's.
fn joined(deadline: Instant) -> ((ws::Reader, ws::Writer), (ws::Reader, ws::Writer)) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    let t = std::thread::spawn(move || ws::connect(&addr, "/").unwrap());
    let (s, _) = l.accept().unwrap();
    let studio = ws::accept(s, &ws::Accept { deadline, ..accept_opts(&[]) }).unwrap();
    (studio, t.join().unwrap())
}

#[test]
fn a_pairing_waits_for_the_turn_only_until_its_own_deadline() {
    let d = common::dir("turn");
    let identity = keys::identity(&d).unwrap();
    let key = Pairing::decode(&pairing::offer(&d, "relay.example:4433").unwrap()).unwrap().key;
    let adm = Arc::new(Admission::new(d.clone(), *identity.seed()));
    // a sends a pairing's message 1 for the open offer, then nothing: it
    // holds the turn to its deadline
    let late = Instant::now() + Duration::from_secs(5);
    let ((mut ar, mut aw), (_a_in, mut a_out)) = joined(late);
    let pkcs8 = EcdsaP256::generate_pkcs8().unwrap();
    let mode = InitiatorMode::Pair { device_id: vec![1], device_public: EcdsaP256::public_key_of(&pkcs8).unwrap(), pairing_key: Secret32::from_bytes(key) };
    let (_state, msg1) = Initiator::start(InitiatorConfig { responder_identity: identity.public_key(), versions: E2E_VERSIONS, mode }).unwrap();
    a_out.send(&msg1).unwrap();
    let held = Arc::clone(&adm);
    let a = std::thread::spawn(move || {
        let got = held.admit(&mut ar, &mut aw, late).map(|_| ());
        (got, Instant::now())
    });
    std::thread::sleep(Duration::from_millis(300));
    // b asks to pair while a has the turn, and its handshake ends first
    let soon = Instant::now() + Duration::from_secs(1);
    let ((mut br, mut bw), (_b_in, mut b_out)) = joined(soon);
    b_out.send(&[0, 0, 0, 0, 0, 1]).unwrap();
    let got = adm.admit(&mut br, &mut bw, soon).map(|_| ());
    let ended = Instant::now();
    assert!(got.is_err(), "b was let in");
    assert!(ended < soon + Duration::from_secs(1), "b waited for the turn {:?} past its deadline", ended.saturating_duration_since(soon));
    assert!(ended >= soon - Duration::from_millis(300), "b did not wait for the turn: ended {:?} before its deadline", soon.saturating_duration_since(ended));
    let (a_got, a_ended) = a.join().unwrap();
    assert!(a_got.is_err() && a_ended >= late - Duration::from_millis(500), "a did not hold the turn meanwhile: {a_got:?}");
    let _ = std::fs::remove_dir_all(&d);
}
