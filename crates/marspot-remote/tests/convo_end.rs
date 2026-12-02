//! How a conversation's subscription ends: for good when the shell says
//! the pane no longer holds it, after a bounded number of tries when the
//! shell keeps dropping it, and a read the shell never answers is
//! refused instead of holding its thread.
//!
//! The shell's side is a control socket served here, as in
//! `resubscribe.rs`.

mod common;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use common::{dir, hello, next, paired, send, studio, studio_with};
use marspot_remote_proto::{Coll, Msg, refusal};

const HB: Duration = Duration::from_secs(20);

const PANES: &str = r#"{"panes":[{"id":1,"cell":"w(1,0,0)","name":"p1","cwd":"/x","state":"awaiting_user","agent":"claude","session":"s1"}]}"#;
const VIEW: &str = r#"{"pane":1,"session":"s1","epoch":"1","rev":"1","snapshot":true,"older":false,"msgs":[]}"#;

/// What the stand-in shell does after it answered `convo.subscribe`.
#[derive(Clone, Copy)]
enum After {
    /// Writes the line the shell ends with when the pane closed.
    Gone,
    /// Hangs up at once.
    Drop,
}

/// Counts of the requests the stand-in took: (events.subscribe,
/// convo.subscribe).
type Counts = Arc<(AtomicUsize, AtomicUsize)>;

/// A control socket at `sock`: the pane list holds pane 1 with session
/// s1, `convo.subscribe` is answered and then handled by `after`, and
/// `convo.read` is never answered.
fn shell(sock: &Path, after: After) -> Counts {
    let _ = std::fs::remove_file(sock);
    let l = UnixListener::bind(sock).unwrap();
    let counts: Counts = Arc::default();
    let n = Arc::clone(&counts);
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(c) = c else { return };
            let n = Arc::clone(&n);
            std::thread::spawn(move || serve(c, after, &n));
        }
    });
    counts
}

fn serve(c: UnixStream, after: After, n: &Counts) {
    let mut r = BufReader::new(c.try_clone().unwrap());
    let mut w = c;
    let mut line = String::new();
    if r.read_line(&mut line).is_err() {
        return;
    }
    if line.contains("\"events.subscribe\"") {
        n.0.fetch_add(1, Ordering::SeqCst);
        let _ = w.write_all(format!("{{\"ok\":true,\"result\":{PANES}}}\n").as_bytes());
    } else if line.contains("\"convo.subscribe\"") {
        n.1.fetch_add(1, Ordering::SeqCst);
        let _ = w.write_all(format!("{{\"ok\":true,\"result\":{VIEW}}}\n").as_bytes());
        match after {
            After::Gone => {
                let _ = w.write_all(b"{\"event\":\"convo\",\"gone\":true}\n");
            }
            After::Drop => return,
        }
    }
    // held open until the other side hangs up
    let _ = r.read_line(&mut line);
}

fn sock(d: &Path) -> PathBuf {
    d.join("control.sock")
}

#[test]
fn a_conversation_whose_pane_closed_is_an_unknown_session_and_not_tried_again() {
    let d = dir("gone");
    let (seed, public, pkcs8) = paired(&d);
    let counts = shell(&sock(&d), After::Gone);
    let (addr, t) = studio(&d, seed, sock(&d), HB);
    let (mut inp, mut out) = hello(&addr, public, &pkcs8);
    inp.set_timeout(Some(Duration::from_secs(10))).unwrap();
    send(&mut out, &Msg::Subscribe { coll: Coll::Convo, session: "s1".into(), cursor: None });
    assert!(matches!(next(&mut inp, &mut out), Msg::ConvoSnapshot { .. }), "no snapshot first");
    let Msg::Refused { code, .. } = next(&mut inp, &mut out) else { panic!("no refusal after the pane closed") };
    assert_eq!(code, refusal::UNKNOWN_SESSION);
    std::thread::sleep(Duration::from_millis(800));
    assert_eq!((counts.0.load(Ordering::SeqCst), counts.1.load(Ordering::SeqCst)), (1, 1), "the subscription was tried again");
    out.close();
    t.join().unwrap().unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_shell_that_drops_every_subscription_is_asked_again_at_the_retry_pace() {
    let d = dir("drops");
    let (seed, public, pkcs8) = paired(&d);
    let counts = shell(&sock(&d), After::Drop);
    let (addr, t) = studio(&d, seed, sock(&d), HB);
    let (mut inp, mut out) = hello(&addr, public, &pkcs8);
    inp.set_timeout(Some(Duration::from_secs(10))).unwrap();
    send(&mut out, &Msg::Subscribe { coll: Coll::Convo, session: "s1".into(), cursor: None });
    assert!(matches!(next(&mut inp, &mut out), Msg::ConvoSnapshot { .. }), "no snapshot first");
    let since = Instant::now();
    std::thread::sleep(Duration::from_millis(1500));
    let (tries, took) = (counts.1.load(Ordering::SeqCst), since.elapsed());
    // one try per 250 ms at most, and some at all
    let most = 2 + (took.as_millis() / 250) as usize;
    assert!((2..=most).contains(&tries), "{tries} subscriptions in {took:?}");
    out.close();
    t.join().unwrap().unwrap();
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn a_read_the_shell_never_answers_is_refused_in_time() {
    let d = dir("stuck");
    let (seed, public, pkcs8) = paired(&d);
    let _counts = shell(&sock(&d), After::Drop);
    let (addr, t) = studio_with(&d, seed, sock(&d), HB, Duration::from_millis(300));
    let (mut inp, mut out) = hello(&addr, public, &pkcs8);
    // without a deadline on the answer the device would wait for good
    inp.set_timeout(Some(Duration::from_secs(10))).unwrap();
    let since = Instant::now();
    send(&mut out, &Msg::ConvoRead { req: 7, session: "s1".into(), before: None, limit: 5, expand: None });
    let Msg::Refused { req, code, .. } = next(&mut inp, &mut out) else { panic!("no refusal") };
    assert_eq!((req, code), (7, refusal::BAD_REQUEST));
    assert!(since.elapsed() < Duration::from_secs(5), "refused only after {:?}", since.elapsed());
    out.close();
    t.join().unwrap().unwrap();
    let _ = std::fs::remove_dir_all(&d);
}
