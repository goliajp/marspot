//! A full stash never drops a message in silence.

use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixListener;
use std::time::Duration;

use marspot_peer::envelope::{self, Header, Mode};
use marspot_peer::frame::{Priority, UserFrame};
use marspot_peer::json::{self, Value};

use super::super::moving_tests::{rig, SID};
use super::super::worker::{Event, MAX_STASH};

fn message(from: &str, id: Option<&str>) -> UserFrame {
    let h = Header { from: from.into(), from_name: Some("asker".into()), from_mode: Some(Mode::Bypass) };
    UserFrame { expect_reply: true, content: envelope::encode(&h, "hello"), from: Some(from.into()), priority: Priority::Next, msg_id: id.map(str::to_string) }
}

/// A Codex note goes before a message, and the threads of its home are
/// read back for what it may have said.
#[test]
fn a_note_goes_before_a_message_and_its_threads_are_read_back() {
    let mut r = rig();
    let key = r.w.bindings[&SID].key;
    r.w.bindings.get_mut(&SID).unwrap().reconciled = true;
    for _ in 0..MAX_STASH {
        r.w.stash.push_back(Event::Rpc { home: r.home.clone(), msg: Value::Null });
    }
    r.w.set_aside(Event::Inbound { key, frame: message("uds:/tmp/cc-socks/9.sock", Some("m-1")), peer_pid: None });
    assert_eq!(r.w.stash.len(), MAX_STASH);
    assert!(matches!(r.w.stash.back(), Some(Event::Inbound { .. })), "the message is kept");
    assert!(!r.w.bindings[&SID].reconciled, "its thread is read back");
}

/// A stash of nothing but messages turns the next one away with a
/// receipt its sender reads, never by dropping one it holds.
#[test]
fn a_stash_of_messages_turns_the_next_away_with_a_receipt() {
    let mut r = rig();
    let key = r.w.bindings[&SID].key;
    let asker = r.root.join("asker.sock");
    let listener = UnixListener::bind(&asker).unwrap();
    let from = format!("uds:{}", asker.display());
    for i in 0..MAX_STASH {
        r.w.stash.push_back(Event::Inbound { key, frame: message(&from, Some(&format!("held-{i}"))), peer_pid: None });
    }
    r.w.set_aside(Event::Inbound { key, frame: message(&from, Some("late-1")), peer_pid: None });
    assert_eq!(r.w.stash.len(), MAX_STASH);
    assert!(matches!(r.w.stash.front(), Some(Event::Inbound { frame, .. }) if frame.msg_id.as_deref() == Some("held-0")), "none it held was dropped");
    let (conn, _) = listener.accept().unwrap();
    // a sender that already wrote and closed refuses the option (EINVAL)
    let _ = conn.set_read_timeout(Some(Duration::from_secs(10)));
    let mut line = String::new();
    BufReader::new(conn).read_line(&mut line).unwrap();
    let v = json::parse(&line).unwrap();
    assert_eq!((v.str_at("status"), v.str_at("drop_reason"), v.str_at("orig_msg_id")), (Some("dropped"), Some("queue-full"), Some("late-1")), "{line}");
}
