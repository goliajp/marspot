//! A device's subscriptions across the shell going away and coming
//! back, as it does when the shell replaces its image; and the bounds on
//! what one device may ask for at once.
//!
//! The shell's side is a control socket served here: one JSON line in,
//! one answer line, then a line per change.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{dir, hello, next, paired, send, studio};
use marspot_remote_proto::{Coll, Msg, refusal};

const HB: Duration = Duration::from_secs(20);

fn row(id: u64) -> String {
    format!(r#"{{"id":{id},"cell":"w(1,0,0)","name":"p{id}","cwd":"/x","state":"awaiting_user","agent":"claude","session":"s{id}"}}"#)
}

fn panes(ids: &[u64]) -> String {
    format!(r#"{{"panes":[{}]}}"#, ids.iter().map(|i| row(*i)).collect::<Vec<_>>().join(","))
}

/// A control socket at `sock` answering `events.subscribe` with `ids`
/// and leaving everything else unanswered; every connection it took is
/// in the list it returns, for the test to hang up on.
fn shell(sock: &Path, ids: &'static [u64]) -> Arc<Mutex<Vec<UnixStream>>> {
    let _ = std::fs::remove_file(sock);
    let l = UnixListener::bind(sock).unwrap();
    let held = Arc::new(Mutex::new(Vec::new()));
    let h = Arc::clone(&held);
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(c) = c else { return };
            // kept before its request comes, so a test can hang up on it
            h.lock().unwrap().push(c.try_clone().unwrap());
            // a connection per thread, as the shell serves them
            std::thread::spawn(move || {
                let mut line = String::new();
                if BufReader::new(c.try_clone().unwrap()).read_line(&mut line).is_ok() && line.contains("\"events.subscribe\"") {
                    let _ = (&c).write_all(format!("{{\"ok\":true,\"result\":{}}}\n", panes(ids)).as_bytes());
                }
                // held open until the test hangs up
                let _ = BufReader::new(c).read_line(&mut line);
            });
        }
    });
    held
}

fn sock(d: &Path) -> PathBuf {
    d.join("control.sock")
}

#[test]
fn the_pane_list_resumes_with_the_difference_after_the_shell_came_back() {
    let d = dir("resume");
    let (seed, public, pkcs8) = paired(&d);
    let first = shell(&sock(&d), &[1]);
    let (addr, t) = studio(&d, seed, sock(&d), HB);
    let (mut inp, mut out) = hello(&addr, public, &pkcs8);
    send(&mut out, &Msg::Subscribe { coll: Coll::Panes, session: String::new(), cursor: None });
    let Msg::PanesSnapshot { rows, .. } = next(&mut inp, &mut out) else { panic!("no snapshot") };
    assert_eq!(rows.iter().map(|r| r.id).collect::<Vec<_>>(), vec![1]);
    // the shell goes away, then a new image listens again with one more pane
    let _ = std::fs::remove_file(sock(&d));
    for c in first.lock().unwrap().drain(..) {
        let _ = c.shutdown(std::net::Shutdown::Both);
    }
    std::thread::sleep(Duration::from_millis(600));
    let _second = shell(&sock(&d), &[1, 2]);
    let Msg::PanesDelta { rows, gone, .. } = next(&mut inp, &mut out) else { panic!("no delta after the shell came back") };
    assert_eq!((rows.iter().map(|r| r.id).collect::<Vec<_>>(), gone), (vec![2], vec![]));
    out.close();
    t.join().unwrap().unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_subscription_that_ended_can_be_asked_for_again() {
    let d = dir("again");
    let (seed, public, pkcs8) = paired(&d);
    let _shell = shell(&sock(&d), &[1]);
    let (addr, t) = studio(&d, seed, sock(&d), HB);
    let (mut inp, mut out) = hello(&addr, public, &pkcs8);
    for _ in 0..2 {
        send(&mut out, &Msg::Subscribe { coll: Coll::Convo, session: "nobody".into(), cursor: None });
        let Msg::Refused { code, .. } = next(&mut inp, &mut out) else { panic!("no refusal") };
        assert_eq!(code, refusal::UNKNOWN_SESSION);
        std::thread::sleep(Duration::from_millis(100));
    }
    out.close();
    t.join().unwrap().unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_device_reads_two_pages_at_once_and_no_more() {
    let d = dir("reads");
    let (seed, public, pkcs8) = paired(&d);
    let held = shell(&sock(&d), &[1]);
    let (addr, t) = studio(&d, seed, sock(&d), HB);
    let (mut inp, mut out) = hello(&addr, public, &pkcs8);
    for req in 1..=3 {
        send(&mut out, &Msg::ConvoRead { req, session: "s1".into(), before: None, limit: 5, expand: None });
    }
    let Msg::Refused { req, code, .. } = next(&mut inp, &mut out) else { panic!("no refusal") };
    assert_eq!((req, code), (3, refusal::TOO_MANY));
    // the two reads wait on the shell; from here on it hangs up on
    // every connection, which ends them, and a read can be asked again
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (h, st) = (Arc::clone(&held), Arc::clone(&stop));
    let drainer = std::thread::spawn(move || {
        while !st.load(std::sync::atomic::Ordering::Relaxed) {
            for c in h.lock().unwrap().drain(..) {
                let _ = c.shutdown(std::net::Shutdown::Both);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    });
    let mut refused = Vec::new();
    while refused.len() < 2 {
        if let Msg::Refused { req, code, .. } = next(&mut inp, &mut out) {
            assert_eq!(code, refusal::BAD_REQUEST);
            refused.push(req);
        }
    }
    refused.sort();
    assert_eq!(refused, vec![1, 2]);
    std::thread::sleep(Duration::from_millis(50));
    send(&mut out, &Msg::ConvoRead { req: 4, session: "s1".into(), before: None, limit: 5, expand: None });
    let Msg::Refused { req, code, .. } = next(&mut inp, &mut out) else { panic!("no answer to the fourth read") };
    assert_eq!((req, code), (4, refusal::BAD_REQUEST), "a read past the two that ended is taken");
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    drainer.join().unwrap();
    out.close();
    t.join().unwrap().unwrap();
    let _ = std::fs::remove_dir_all(&d);
}
