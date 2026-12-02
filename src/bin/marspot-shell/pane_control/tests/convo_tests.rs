//! `convo.subscribe` on the shell's side: a subscription whose pane
//! closed or whose agent left ends with a gone line, though its record
//! is never written again.

use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use marspot_peer::control::ConvoSubscribeArgs;
use marspot_peer::json::Value;
use marspot_term::session_registry::{SessionEntry, write_session_entry};

use super::super::caller::{CallerKey, Peer};
use super::super::config::Config;
use super::super::conn::Conn;
use super::super::ops_remote;
use super::{ctx, entry, hub_at, temp};
use crate::plugins::claudecode::{ClaudePane, put_sessions};

const FIXTURE: &str = include_str!("../../../../../crates/marspot-adapters/src/claude/fixtures/convo_session.jsonl");

/// Pane `sid` alive in the registry, holding session `uuid` whose
/// record is in `dir`.
fn bound(sid: u64, uuid: &str, dir: &Path) -> SessionEntry {
    std::fs::write(dir.join(format!("{uuid}.jsonl")), FIXTURE).unwrap();
    put_sessions(vec![ClaudePane { sid, uuid: uuid.into(), transcripts: Some(dir.to_path_buf()) }]);
    let e = SessionEntry { pid: std::process::id() as i32, ..entry(sid, "/w/convo") };
    write_session_entry(&e).unwrap();
    e
}

fn next(r: &mut BufReader<UnixStream>) -> Value {
    let mut s = String::new();
    r.read_line(&mut s).expect("a line before the read timeout");
    marspot_peer::json::parse(s.trim()).unwrap()
}

/// Subscribe to pane `sid`, take the answer, `end` it, and return the
/// line that followed and what the subscription returned.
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
        let last = next(&mut r);
        (last, sub.join().unwrap())
    })
}

#[test]
fn pane_control_convo_subscription_ends_when_its_agent_leaves() {
    let _sandbox = marspot_term::test_env::sandbox_state_dir();
    let dir = temp("convo-left");
    let e = bound(5601, "s-left", &dir);
    let (last, ok) = follow_until(5601, e, |_| true, || put_sessions(Vec::new()));
    assert_eq!(last.get("gone").and_then(Value::bool), Some(true), "{}", last.to_json());
    assert!(ok);
}

static CLOSED: AtomicBool = AtomicBool::new(false);

#[test]
fn pane_control_convo_subscription_ends_when_its_pane_closes() {
    let _sandbox = marspot_term::test_env::sandbox_state_dir();
    let dir = temp("convo-closed");
    let e = bound(5602, "s-closed", &dir);
    // the binding still stands: only the pane's closing rings
    let (last, ok) = follow_until(5602, e, |_| !CLOSED.load(Ordering::Acquire), || {
        CLOSED.store(true, Ordering::Release);
        crate::agentsvc::convo::panes_closed(&|sid| sid != 5602);
    });
    assert_eq!(last.get("gone").and_then(Value::bool), Some(true), "{}", last.to_json());
    assert!(ok);
}
