//! `convo.subscribe` on the shell's side: a subscription whose pane
//! closed or whose agent left ends with a gone line, though its record
//! is never written again; a pane the observation does not list while
//! it still runs wakes nobody, and one that ended rings its subscribers
//! on every sweep until they leave.
//!
//! Each test binds its own pane id through `TestPane`, never through
//! the list a scan publishes, so tests running at once in one process
//! do not undo each other's bindings.

use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use marspot_peer::control::ConvoSubscribeArgs;
use marspot_peer::json::Value;
use marspot_term::session_registry::{SessionEntry, write_session_entry};

use super::super::caller::{CallerKey, Peer};
use super::super::config::Config;
use super::super::conn::Conn;
use super::super::ops_remote;
use super::{ctx, entry, hub_at, temp};
use crate::agentsvc::convo;
use crate::plugins::claudecode::{ClaudePane, TestPane};

const FIXTURE: &str = include_str!("../../../../../crates/marspot-adapters/src/claude/fixtures/convo_session.jsonl");

/// Pane `sid` alive in the registry, holding session `uuid` whose
/// record is in `dir`.
fn bound(sid: u64, uuid: &str, dir: &Path) -> (SessionEntry, TestPane) {
    std::fs::write(dir.join(format!("{uuid}.jsonl")), FIXTURE).unwrap();
    let pane = TestPane::bind(ClaudePane { sid, uuid: uuid.into(), transcripts: Some(dir.to_path_buf()) });
    let e = SessionEntry { pid: std::process::id() as i32, ..entry(sid, "/w/convo") };
    write_session_entry(&e).unwrap();
    (e, pane)
}

fn next(r: &mut BufReader<UnixStream>) -> Value {
    let mut s = String::new();
    r.read_line(&mut s).expect("a line before the read timeout");
    marspot_peer::json::parse(s.trim()).unwrap()
}

/// Subscribe to pane `sid`, take the answer, `end` it, and return the
/// gone line that followed and what the subscription returned.
fn follow_until(sid: u64, e: SessionEntry, alive: fn(u64) -> bool, end: impl FnOnce()) -> (Value, bool) {
    let (hub, _rx) = hub_at(&temp("convo"));
    let (ours, theirs) = UnixStream::pair().unwrap();
    theirs.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let mut r = BufReader::new(theirs);
    std::thread::scope(|s| {
        let hub = &hub;
        let sub = s.spawn(move || {
            let c = ctx(CallerKey::External, vec![e], Config::default());
            let mut conn = Conn::new(hub, Peer::default(), None);
            conn.out = Some(ours);
            conn.alive = alive;
            ops_remote::convo_subscribe(&mut conn, &c, &ConvoSubscribeArgs { target: sid.to_string(), cursor: None }).is_ok()
        });
        let first = next(&mut r);
        assert_eq!(first.get("ok").and_then(Value::bool), Some(true), "{}", first.to_json());
        end();
        // messages written as the pane ended may come before its end
        let last = loop {
            let l = next(&mut r);
            if l.get("gone").is_some() {
                break l;
            }
        };
        (last, sub.join().unwrap())
    })
}

#[test]
fn pane_control_convo_subscription_ends_when_its_agent_leaves() {
    let _sandbox = marspot_term::test_env::sandbox_state_dir();
    let dir = temp("convo-left");
    let (e, pane) = bound(5601, "s-left", &dir);
    let (last, ok) = follow_until(5601, e, |_| true, || pane.leave());
    assert_eq!(last.get("gone").and_then(Value::bool), Some(true), "{}", last.to_json());
    assert!(ok);
}

static CLOSED: AtomicBool = AtomicBool::new(false);

#[test]
fn pane_control_convo_subscription_ends_when_its_pane_closes() {
    let _sandbox = marspot_term::test_env::sandbox_state_dir();
    let dir = temp("convo-closed");
    let (e, _pane) = bound(5602, "s-closed", &dir);
    let alive = |_: u64| !CLOSED.load(Ordering::Acquire);
    // the binding still stands: only the pane's closing rings
    let (last, ok) = follow_until(5602, e, alive, || {
        CLOSED.store(true, Ordering::Release);
        convo::panes_closed(&|sid| sid != 5602, &alive);
    });
    assert_eq!(last.get("gone").and_then(Value::bool), Some(true), "{}", last.to_json());
    assert!(ok);
}

static RUNS: AtomicBool = AtomicBool::new(true);

#[test]
fn pane_control_convo_an_unlisted_pane_that_still_runs_rings_nobody() {
    let _sandbox = marspot_term::test_env::sandbox_state_dir();
    let dir = temp("convo-unlisted");
    let (_e, _pane) = bound(5603, "s-unlisted", &dir);
    let rung = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&rung);
    let id = convo::subscribe(5603, Arc::new(move || {
        count.fetch_add(1, Ordering::AcqRel);
    })).unwrap();
    let unlisted = |sid: u64| sid != 5603;
    let alive = |_: u64| RUNS.load(Ordering::Acquire);
    for _ in 0..3 {
        convo::panes_closed(&unlisted, &alive);
    }
    assert_eq!(rung.load(Ordering::Acquire), 0, "a pane that still runs is rung for nothing");
    RUNS.store(false, Ordering::Release);
    for _ in 0..3 {
        convo::panes_closed(&unlisted, &alive);
    }
    assert!(rung.load(Ordering::Acquire) >= 1, "its end rings");
    convo::unsubscribe(5603, id);
}

static GONE: AtomicBool = AtomicBool::new(false);

#[test]
fn pane_control_convo_an_ended_pane_rings_until_its_subscribers_leave() {
    let _sandbox = marspot_term::test_env::sandbox_state_dir();
    let dir = temp("convo-ended");
    let (_e, _pane) = bound(5604, "s-ended", &dir);
    let count = |n: &Arc<AtomicUsize>| {
        let n = Arc::clone(n);
        Arc::new(move || {
            n.fetch_add(1, Ordering::AcqRel);
        })
    };
    let waiting = Arc::new(AtomicUsize::new(0));
    let first = convo::subscribe(5604, count(&waiting)).unwrap();
    let unlisted = |sid: u64| sid != 5604;
    let alive = |_: u64| !GONE.load(Ordering::Acquire);
    GONE.store(true, Ordering::Release);
    convo::panes_closed(&unlisted, &alive);
    convo::panes_closed(&unlisted, &alive);
    assert_eq!(waiting.load(Ordering::Acquire), 2, "a subscriber still waiting after the end ring is rung again");
    let late = Arc::new(AtomicUsize::new(0));
    let second = convo::subscribe(5604, count(&late)).unwrap();
    convo::panes_closed(&unlisted, &alive);
    assert_eq!(late.load(Ordering::Acquire), 1, "a subscriber that came after the end ring is rung");
    convo::unsubscribe(5604, first);
    convo::unsubscribe(5604, second);
}

static WRITTEN_GONE: AtomicBool = AtomicBool::new(false);
static SWEEPS_STOP: AtomicBool = AtomicBool::new(false);

#[test]
fn pane_control_convo_subscription_ends_when_its_pane_closes_as_its_record_is_written() {
    let _sandbox = marspot_term::test_env::sandbox_state_dir();
    let dir = temp("convo-written");
    let (e, _pane) = bound(5605, "s-written", &dir);
    let record = dir.join("s-written.jsonl");
    let alive = |_: u64| !WRITTEN_GONE.load(Ordering::Acquire);
    let mut sweeper = None;
    // the end and a last write ring at about the same time; later sweeps
    // must still reach a subscription that sent those messages and waits
    let (last, ok) = follow_until(5605, e, alive, || {
        WRITTEN_GONE.store(true, Ordering::Release);
        let mut f = std::fs::OpenOptions::new().append(true).open(&record).unwrap();
        std::io::Write::write_all(&mut f, FIXTURE.as_bytes()).unwrap();
        convo::panes_closed(&|sid| sid != 5605, &alive);
        sweeper = Some(std::thread::spawn(move || {
            while !SWEEPS_STOP.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(50));
                convo::panes_closed(&|sid| sid != 5605, &alive);
            }
        }));
    });
    SWEEPS_STOP.store(true, Ordering::Release);
    if let Some(t) = sweeper {
        t.join().unwrap();
    }
    assert_eq!(last.get("gone").and_then(Value::bool), Some(true), "{}", last.to_json());
    assert!(ok);
}
