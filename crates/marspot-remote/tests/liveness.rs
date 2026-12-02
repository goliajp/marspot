//! A connection that does not do its part is let go: no upgrade by the
//! deadline, a web page that is not ours, a device that stops reading
//! or stops answering.

mod common;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use common::{dir, hello, next, paired, send, studio};
use marspot_remote::{link, ws};
use marspot_remote_proto::{Coll, Msg};

fn pair() -> (TcpStream, TcpStream) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let c = TcpStream::connect(l.local_addr().unwrap()).unwrap();
    (l.accept().unwrap().0, c)
}

const UPGRADE: &str = "GET / HTTP/1.1\r\nHost: x\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n";

#[test]
fn a_peer_that_sends_nothing_is_let_go_at_the_deadline() {
    let (s, mut c) = pair();
    let t = Instant::now();
    let a = ws::Accept { deadline: t + Duration::from_millis(300), write_within: Duration::from_secs(1), origins: &[] };
    let at = std::thread::spawn(move || {
        // one byte a while, as a slow peer would
        for _ in 0..20 {
            let _ = c.write_all(b"G");
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    let err = ws::accept(s, &a).err().expect("no upgrade came");
    // a socket read timeout is WouldBlock on macOS, TimedOut past the deadline
    assert!(matches!(err.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock), "{err}");
    assert!(t.elapsed() < Duration::from_millis(1500), "{:?}", t.elapsed());
    at.join().unwrap();
}

#[test]
fn a_web_page_that_is_not_ours_is_refused() {
    let ours = vec!["https://app.example".to_string()];
    for (origin, ok) in [("https://evil.example", false), ("https://app.example", true)] {
        let (s, mut c) = pair();
        c.write_all(format!("{UPGRADE}Origin: {origin}\r\n\r\n").as_bytes()).unwrap();
        let a = ws::Accept { deadline: Instant::now() + Duration::from_secs(5), write_within: Duration::from_secs(1), origins: &ours };
        let got = ws::accept(s, &a);
        assert_eq!(got.is_ok(), ok, "{origin}");
        let mut answer = [0u8; 12];
        c.read_exact(&mut answer).unwrap();
        assert_eq!(&answer, if ok { b"HTTP/1.1 101" } else { b"HTTP/1.1 403" }, "{origin}");
    }
    let (s, mut c) = pair();
    c.write_all(format!("{UPGRADE}\r\n").as_bytes()).unwrap();
    assert!(ws::accept(s, &common::accept_opts(&ours)).is_ok(), "a native client names no page");
}

#[test]
fn a_peer_that_does_not_read_fails_the_write_in_time() {
    let (s, mut c) = pair();
    c.write_all(format!("{UPGRADE}\r\n").as_bytes()).unwrap();
    let a = ws::Accept { deadline: Instant::now() + Duration::from_secs(5), write_within: Duration::from_millis(300), origins: &[] };
    let (_r, mut w) = ws::accept(s, &a).unwrap();
    let big = vec![7u8; 512 * 1024];
    let t = Instant::now();
    let failed = (0..400).any(|_| w.send(&big).is_err());
    assert!(failed, "64 MiB went into a peer that reads nothing");
    assert!(t.elapsed() < Duration::from_secs(10), "{:?}", t.elapsed());
    drop(c);
}

#[test]
fn a_device_that_answers_nothing_is_dropped_after_two_heartbeats() {
    let d = dir("silent");
    let (seed, public, pkcs8) = paired(&d);
    let (addr, t) = studio(&d, seed, d.join("no-shell.sock"), Duration::from_millis(200));
    let (_inp, _out) = hello(&addr, public, &pkcs8);
    let started = Instant::now();
    // the device keeps its socket open and reads nothing more
    while !t.is_finished() {
        assert!(started.elapsed() < Duration::from_secs(5), "the silent device is still served");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(started.elapsed() >= Duration::from_millis(300), "dropped before two heartbeats: {:?}", started.elapsed());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_device_that_answers_pings_stays() {
    let d = dir("alive");
    let (seed, public, pkcs8) = paired(&d);
    let (addr, t) = studio(&d, seed, d.join("no-shell.sock"), Duration::from_millis(100));
    let (mut inp, mut out) = hello(&addr, public, &pkcs8);
    inp.set_timeout(Some(Duration::from_millis(50))).unwrap();
    let mut pings = 0;
    let until = Instant::now() + Duration::from_millis(800);
    while Instant::now() < until {
        match inp.recv() {
            Ok(link::Incoming::Ping(p)) => {
                pings += 1;
                out.pong(&p).unwrap();
            }
            Ok(_) => {}
            Err(_) => {}
        }
    }
    assert!(pings >= 2, "pinged {pings} times");
    assert!(!t.is_finished(), "a device that answered was dropped");
    inp.set_timeout(None).unwrap();
    send(&mut out, &Msg::Unsubscribe { coll: Coll::Panes, session: String::new() });
    send(&mut out, &Msg::Subscribe { coll: Coll::Panes, session: String::new(), cursor: None });
    assert!(matches!(next(&mut inp, &mut out), Msg::Refused { .. }), "the channel still carries requests");
    out.close();
    t.join().unwrap().unwrap();
    let _ = std::fs::remove_dir_all(&d);
}
