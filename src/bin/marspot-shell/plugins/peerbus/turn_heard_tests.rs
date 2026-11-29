//! A running turn is published only while the worker can still hear it
//! end: the codex switch reads it to leave out its quit keys, and a turn
//! whose `turn/completed` can no longer arrive would make every switch
//! after an unsubscribe skip them.

use marspot_peer::json;

use super::super::moving::{Ask, Verdict};
use super::super::views::threads;
use super::super::worker::Event;
use super::{rig, Rig, SID, T};

fn hear_turn_start(r: &mut Rig) {
    let note = json::parse(&format!(r#"{{"method":"turn/started","params":{{"threadId":"{T}","turn":{{"id":"turn-1"}}}}}}"#)).unwrap();
    r.w.on_note(&r.home.clone(), &note);
    r.w.publish();
}

/// What the switch's quit asks right before the keys.
fn busy(r: &Rig) -> bool {
    crate::plugins::codex::pane::turn_running(SID, r.codex)
}

#[test]
fn a_heard_turn_is_busy_until_the_timed_move_unsubscribes() {
    let mut r = rig();
    assert!(r.w.bindings[&SID].subscribed, "the rig hears its thread");
    hear_turn_start(&mut r);
    assert!(threads()[&SID].turn_running && busy(&r), "a turn the worker heard start and can hear end");

    // the move interrupts the turn and unsubscribes: its end is never heard
    assert!(matches!(r.verdict_of(true), Verdict::Go { .. }));
    assert_eq!(r.daemon.asked("thread/unsubscribe"), 1);
    r.w.publish();
    assert!(!threads()[&SID].turn_running, "{:?}", threads()[&SID]);
    assert!(!busy(&r), "the switch types its quit keys");

    // the switch did not happen: subscribed again, the old turn stays gone
    r.w.on_move(Ask::End { sid: SID, codex: r.codex });
    r.w.publish();
    assert!(r.w.bindings[&SID].subscribed);
    assert!(!busy(&r), "a turn heard before the gap is not brought back");
}

#[test]
fn a_closed_daemon_connection_drops_the_turn_it_was_running() {
    let mut r = rig();
    hear_turn_start(&mut r);
    assert!(busy(&r) && r.w.conns.contains_key(&r.home));
    r.w.stash.push_back(Event::RpcClosed { home: r.home.clone() });
    r.w.stash.push_back(Event::Stop);
    r.w.serve();
    assert!(!r.w.bindings[&SID].subscribed);
    assert!(!busy(&r), "nothing left that could say the turn ended");
}
