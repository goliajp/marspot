use marspot_term::id_hash::IdSet;
use std::sync::Arc;

use marspot_proc::ProcId;
use marspot_peer::control::AgentKind;

use super::{Move, Moved, note_move, write_moves};
use crate::plugins::helpers::table::{Event, Started};
use crate::plugins::helpers::tests::{feed, shared_at, started, temp};
use crate::plugins::helpers::work::Job;
use crate::plugins::helpers::{Shared, names, rebuild, records, timers};
use crate::plugins::peerbus::Conversation;

const OLD: ProcId = ProcId { pid: 50, start_us: 5 };
const NEW: ProcId = ProcId { pid: 60, start_us: 6 };

fn in_conversation(agent: ProcId, id: &str) -> Conversation {
    Conversation { agent, id: id.into() }
}

/// Pane 1 handed from `left` (in `from`) to `to`, going on with `resumed`.
fn moved(from: Option<&str>, left: ProcId, to: ProcId, resumed: Option<&str>) -> Move {
    Move { m: Moved { pane: 1, from: from.map(String::from), left, resumed: resumed.map(String::from) }, to }
}

/// Move `m`, written down.
fn handed(s: &Shared, m: Move) {
    note_move(s, m);
    write_moves(s);
}

/// The worker looks at the waiting parents, with agent `proc` in
/// conversation `conv` by its own record, if any; every agent waited on
/// is alive.
fn look(s: &Shared, now: Option<(ProcId, &str)>) {
    names::look(s, &|_| true, |heir| now.filter(|(p, _)| *p == heir).map(|(p, id)| in_conversation(p, id)));
}

/// The parent conversation helper `sid` belongs to now.
fn conv(s: &Shared, sid: u64) -> Option<String> {
    s.table().map[&sid].conv.clone()
}

fn by(conv: &str) -> Event {
    Event::started(Started { conv: Some(conv.into()), ..started(1, "claude", AgentKind::Codex) })
}

#[test]
fn helpers_follow_their_parent_to_the_agent_it_is_handed_to() {
    let dir = temp("handed");
    let (s, _rx) = shared_at(&dir);
    feed(&s, 10, vec![by("one")]);
    feed(&s, 11, vec![by("earlier")]);
    let carried = || {
        let ev = Event::Carried(Box::new(s.table().map[&10].clone()));
        assert_eq!(records::parse(&records::line(1, 1, 10, &ev)), Some((1, 10, ev)));
    };
    assert_eq!(conv(&s, 10).as_deref(), Some("one"), "nothing was handed over yet");

    // to a new conversation, which has no name until the agent says so
    handed(&s, moved(Some("one"), OLD, NEW, None));
    look(&s, None);
    assert_eq!(conv(&s, 10).as_deref(), Some("one"), "no name yet");
    assert_eq!(s.table().map[&10].heir, Some(NEW));
    look(&s, Some((ProcId { pid: 60, start_us: 7 }, "x")));
    assert_eq!(conv(&s, 10).as_deref(), Some("one"), "not the agent it was handed to");
    carried();
    look(&s, Some((NEW, "two")));
    assert_eq!(conv(&s, 10).as_deref(), Some("two"));
    assert_eq!(s.table().map[&10].heir, None);
    assert_eq!(conv(&s, 11).as_deref(), Some("earlier"), "started by an earlier conversation");
    carried();

    // and back, to the one the pane had there
    handed(&s, moved(Some("two"), NEW, OLD, Some("one")));
    assert_eq!(conv(&s, 10).as_deref(), Some("one"));
    assert_eq!(records::replay(&s.log, &|_| None).unwrap().table, *s.table());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn helpers_handed_on_before_the_agent_named_its_conversation_still_follow() {
    let dir = temp("handedon");
    let (s, _rx) = shared_at(&dir);
    feed(&s, 10, vec![by("one")]);
    handed(&s, moved(Some("one"), OLD, NEW, None));
    let third = ProcId { pid: 70, start_us: 7 };
    handed(&s, moved(None, NEW, third, None));
    look(&s, Some((third, "three")));
    assert_eq!(conv(&s, 10).as_deref(), Some("three"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn helpers_two_moves_before_the_worker_comes_to_them_are_one() {
    let dir = temp("movetwice");
    let (s, _rx) = shared_at(&dir);
    feed(&s, 10, vec![by("one")]);
    let third = ProcId { pid: 80, start_us: 8 };
    note_move(&s, moved(Some("one"), OLD, NEW, None));
    note_move(&s, moved(None, NEW, third, None));
    // another agent's move of the pane takes none of them along
    note_move(&s, moved(None, ProcId { pid: 90, start_us: 9 }, OLD, None));
    write_moves(&s);
    assert_eq!(s.table().map[&10].heir, Some(third));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn helpers_a_move_is_written_down_by_the_worker_with_its_queue_full() {
    let dir = temp("movefull");
    let s = Arc::new(Shared::at(dir.join("events.log")));
    rebuild::begin(&s, IdSet::default).unwrap();
    feed(&s, 10, vec![by("one")]);
    while s.queue(Job::Wake) {}
    note_move(&s, moved(Some("one"), OLD, NEW, None));
    assert!(within(|| s.table().map[&10].heir == Some(NEW)));
    s.park();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn helpers_follow_the_first_conversation_their_parent_was_handed_to_not_one_after_a_clear() {
    let dir = temp("handedclear");
    let (s, _rx) = shared_at(&dir);
    feed(&s, 10, vec![by("one")]);
    handed(&s, moved(Some("one"), OLD, NEW, None));
    assert_eq!(timers::sleep_for(&s), None, "no clock while it waits for a name");
    look(&s, None);
    look(&s, Some((OLD, "one")));
    assert!(s.lock().names.unnamed.contains(&1), "still waiting");
    look(&s, Some((NEW, "two")));
    assert!(s.lock().names.unnamed.is_empty(), "found");
    // the first conversation found is followed; a /clear after it is a new one
    assert_eq!(conv(&s, 10).as_deref(), Some("two"));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn helpers_wait_for_a_name_as_long_as_the_agent_lives_and_follow_none_after() {
    let dir = temp("handedlate");
    let (s, _rx) = shared_at(&dir);
    feed(&s, 10, vec![by("one")]);
    handed(&s, moved(Some("one"), OLD, NEW, None));
    // however long it takes: there is no clock to run out
    for _ in 0..3 {
        look(&s, None);
    }
    assert!(s.lock().names.unnamed.contains(&1));
    // it left before naming one: whatever comes there next is not followed
    names::look(&s, &|p| p != NEW, |_| None);
    assert!(s.lock().names.unnamed.is_empty());
    look(&s, Some((NEW, "two")));
    assert_eq!(conv(&s, 10).as_deref(), Some("one"), "nothing is followed after");
    assert_eq!(s.table().map[&10].heir, Some(NEW));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn helpers_waiting_for_a_name_at_a_start_follow_none() {
    let dir = temp("handedstart");
    let (s, _rx) = shared_at(&dir);
    feed(&s, 10, vec![by("one"), Event::TaskDelivered]);
    handed(&s, moved(Some("one"), OLD, NEW, None));
    // the user may have cleared it while no shell ran
    let again = Arc::new(Shared::at(s.log.clone()));
    rebuild::begin(&again, || IdSet::from_iter([10])).unwrap();
    assert_eq!(again.table().map[&10].heir, Some(NEW));
    assert!(again.lock().names.unnamed.is_empty() && !again.lock().names.watching());
    look(&again, Some((NEW, "after-clear")));
    assert_eq!(conv(&again, 10).as_deref(), Some("one"));
    again.park();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Wait up to 10 s for `done`.
fn within(done: impl Fn() -> bool) -> bool {
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !done() {
        if std::time::Instant::now() >= until {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    true
}
