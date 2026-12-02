//! What an unauthenticated peer can hold: a refused peer's linger ends
//! `LINGER` after it starts however much the peer sends, and never past
//! the handshake's deadline; the process takes `MAX_UNAUTHENTICATED`
//! peers in their handshake at once, closes any more at once, and lets
//! each go at `HANDSHAKE_WITHIN` from its accept even when it trickles
//! bytes, which a time per read would not.

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::accept_opts;
use marspot_remote::admit::{LINGER, linger};
use marspot_remote::{HANDSHAKE_WITHIN, MAX_UNAUTHENTICATED, ws};

/// A studio-side reader over loopback whose device sends a message
/// every `every` for 3 s (or nothing), as a peer that will not let go
/// would.
fn peer(deadline: Instant, every: Option<Duration>) -> (ws::Reader, ws::Writer, std::thread::JoinHandle<()>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap().to_string();
    let t = std::thread::spawn(move || {
        let (_r, mut w) = ws::connect(&addr, "/").unwrap();
        let at = Instant::now();
        while at.elapsed() < Duration::from_secs(3) {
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
    // a message every 700 ms: each read is well within the cap, so a cap
    // per read would hold the carrier for four of them, 2.8 s
    let took = lingered(far(), Some(Duration::from_millis(700)));
    assert!(took >= LINGER - Duration::from_millis(50) && took < LINGER + Duration::from_millis(300), "{took:?}");
    // a fast peer reaches the cap on reads first
    let took = lingered(far(), Some(Duration::from_millis(50)));
    assert!(took < Duration::from_secs(1), "{took:?}");
    // the handshake's deadline comes first: a linger does not extend it
    let took = lingered(Instant::now() + Duration::from_millis(400), None);
    assert!(took < Duration::from_millis(600), "{took:?}");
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
        if let Ok(s) = std::fs::read_to_string(d.join("listen")) {
            return (proc, s.trim().to_string());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the process never listened");
}

/// Whether the process ended the connection within `within`.
fn ended_within(c: &mut TcpStream, within: Duration) -> bool {
    c.set_read_timeout(Some(within)).unwrap();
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
