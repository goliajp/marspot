//! Messages whose senders asked for no answer: held while the pane they
//! are for is idle, handed over with its next turn or after the hold
//! limit, in the order they were accepted.

use super::book::Book;
use super::event::{Ev, Kind};
use super::log_tests::{Dir, T0, reopen, take};
use super::machine::{MINUTE, Phase};
use super::machine_tests::{A, R, T, accepted, delivers};
use super::step::{Input, Out, Submit};
use super::store::RETENTION;

const B: &str = "other#3003";
const LIMIT: i64 = 30 * MINUTE;

fn no_reply(id: &str, from: &str, to: &str) -> Input {
    Input::Submit(Submit {
        id: id.into(),
        from: from.into(),
        to: to.into(),
        body: format!("marspot-expect-reply: no\ntext of {id}"),
        in_reply_to: None,
        expect_reply: false,
        name: None,
        refuse: None,
    })
}

fn ids(out: &Out) -> Vec<String> {
    delivers(out).into_iter().map(|(id, ..)| id).collect()
}

fn phase_name(t: &T, id: &str) -> Option<&'static str> {
    t.phase(id).map(Phase::name)
}

#[test]
fn a_message_that_asks_no_reply_waits_while_its_pane_is_idle() {
    let mut t = T::new();
    let out = t.go(no_reply("h", A, R));
    assert!(delivers(&out).is_empty(), "an idle pane is not woken: {:?}", out.effects);
    assert_eq!(phase_name(&t, "h"), Some("held"));
    let status = t.mail.status("h").unwrap();
    assert!(status.starts_with("held for") && !status.contains("handed"), "{status}");
    assert!(status.contains("UTC at the latest"), "{status}");
}

#[test]
fn a_turn_started_for_anything_else_takes_the_held_messages_along() {
    let mut t = T::new();
    t.go(no_reply("h1", A, R));
    t.at(1_000).go(no_reply("h2", B, R));
    t.go(no_reply("x", A, B));
    let out = t.at(2_000).turn_mid(R, "t1", &[]);
    assert_eq!(ids(&out), ["h1", "h2"], "both, in the order they were accepted, and only those for R");
    let notes: Vec<_> = delivers(&out).into_iter().map(|(.., n)| n.unwrap_or_default()).collect();
    assert!(notes.iter().all(|n| n.contains("do not answer")), "{notes:?}");
    assert_eq!(phase_name(&t, "x"), Some("held"));
}

#[test]
fn a_pane_at_work_gets_it_at_once() {
    let mut t = T::new();
    t.turn_mid(R, "t1", &[]);
    let out = t.at(1_000).go(no_reply("h", A, R));
    assert_eq!(ids(&out), ["h"]);
    t.end(R, "t1", None);
    let out = t.at(2_000).go(no_reply("h2", A, R));
    assert!(delivers(&out).is_empty(), "idle again once its turn ended");
}

#[test]
fn a_message_that_owes_an_answer_goes_at_once_and_held_ones_go_first() {
    let mut t = T::new();
    t.go(no_reply("h", A, R));
    let out = t.at(1_000).send("q", B, R, None);
    assert_eq!(ids(&out), ["h", "q"]);
    assert_eq!(t.phase("q"), Some(Phase::Accepted));
}

#[test]
fn held_messages_go_together_once_the_first_has_waited_the_limit() {
    let mut t = T::new();
    t.go(no_reply("h1", A, R));
    t.at(10 * MINUTE).go(no_reply("h2", B, R));
    assert!(t.mail.next_due().is_some_and(|d| d <= T0 + LIMIT), "the process wakes for it");
    let out = t.at(LIMIT - 1).go(Input::Tick);
    assert!(delivers(&out).is_empty());
    let out = t.at(LIMIT).go(Input::Tick);
    assert_eq!(ids(&out), ["h1", "h2"]);
    // handed over now, it waits the usual limit from here
    let out = t.at(LIMIT + 29 * MINUTE).go(Input::Tick);
    assert!(out.events.iter().all(|e| !matches!(e.ev, Ev::Failed { .. })), "{:?}", out.events);
}

#[test]
fn a_released_message_is_closed_when_a_turn_takes_it_up() {
    let mut t = T::new();
    t.go(no_reply("h", A, R));
    t.turn_mid(R, "t1", &[]);
    t.handed("h", "r1");
    assert!(t.mail.status("h").unwrap().contains("handed to"));
    t.turn_mid(R, "t1", &["h"]);
    assert_eq!(t.phase("h"), None, "closed: no answer owed");
    let ended = t.mail.asked(A).to_json();
    assert!(ended.contains("taken up by"), "{ended}");
}

#[test]
fn thirty_two_held_messages_go_without_waiting() {
    let mut t = T::new();
    for i in 0..31 {
        assert!(delivers(&t.go(no_reply(&format!("h{i:02}"), A, R))).is_empty());
    }
    let out = t.go(no_reply("h31", A, R));
    assert_eq!(ids(&out).len(), 32);
}

#[test]
fn a_new_session_a_kick_or_a_restart_leaves_held_messages_held() {
    let mut t = T::new();
    t.go(no_reply("h", A, R));
    for input in [Input::SessionChanged { pane: R.into(), session: "r2".into() }, Input::Kick, Input::Recover, Input::Tick] {
        let out = t.go(input);
        assert!(delivers(&out).is_empty() && out.effects.is_empty(), "{:?}", out.effects);
        assert_eq!(phase_name(&t, "h"), Some("held"));
    }
}

#[test]
fn the_pane_closing_fails_held_messages_and_tells_their_senders() {
    let mut t = T::new();
    t.go(no_reply("h", A, R));
    let out = t.go(Input::PaneClosed { pane: R.into() });
    assert!(out.events.iter().any(|e| e.id == "h" && matches!(e.ev, Ev::Failed { .. })));
    let told: Vec<_> = delivers(&out).into_iter().map(|(_, p, _)| p).collect();
    assert_eq!(told, [A], "the sender hears it failed");
}

#[test]
fn answers_and_marspots_notices_are_not_held() {
    let mut t = T::started();
    // an answer to the open question q from A, sent asking for none
    let out = t.go(Input::Submit(Submit { in_reply_to: Some("q".into()), ..match no_reply("a", R, A) {
        Input::Submit(s) => s,
        _ => unreachable!(),
    } }));
    assert_eq!(ids(&out), ["a"], "an asker waits for its answer");
    let out = t.go(no_reply("n", "marspot", B));
    assert_eq!(ids(&out), ["n"], "marspot's own notices say what is needed now");
}

/// A Codex turn's text for a question sent around the record goes back
/// marked as asking no answer; it is an answer all the same.
#[test]
fn a_relayed_answer_to_a_question_the_record_never_had_is_not_held() {
    use crate::envelope::Header;
    use crate::frame::Priority;
    let h = Header { from: "uds:/tmp/cc-socks/mp-abcdef-22.sock".into(), from_name: Some(R.into()), from_mode: None };
    let content = crate::envelope::encode_from_plugin(&h, Some(super::letter::RELAY_PLUGIN), "marspot-expect-reply: no\n(Relayed by marspot)\n\nyes");
    let body = crate::frame::user_line(&content, "uds:/tmp/cc-socks/mp-abcdef-22.sock", Priority::Next, "r-1");
    let mut t = T::new();
    let out = t.go(Input::Submit(Submit { id: "r-1".into(), from: R.into(), to: A.into(), body, in_reply_to: None, expect_reply: false, name: None, refuse: None }));
    assert_eq!(ids(&out), ["r-1"]);
}

#[test]
fn the_word_that_a_relayed_answer_arrived_waits_for_the_answering_panes_next_turn() {
    let who = Some(super::letter::Who { name: R.into(), mode: None, tell: true });
    let mut t = T::started();
    t.go(Input::TurnEnded { pane: R.into(), turn: "t1".into(), text: Some("x".into()), who });
    let out = t.handed("gen-1", "a1");
    let told: Vec<_> = accepted(&out).into_iter().filter(|(_, k)| *k == Kind::Notice).collect();
    assert_eq!(told.len(), 1);
    assert!(delivers(&out).is_empty(), "R is idle: it is not woken to hear it");
    let out = t.turn_mid(R, "t2", &[]);
    assert_eq!(ids(&out), [told[0].0.clone()]);
}

#[test]
fn a_held_message_is_still_held_after_a_restart() {
    for snapshot in [true, false] {
        let d = Dir::new();
        let mut b = Book::open(&d.0, RETENTION).unwrap();
        let mut n = 0;
        take(&mut b, no_reply("h", A, R), T0, &mut n);
        if snapshot {
            b.log.snapshot(&b.mail).unwrap();
        }
        let before = b.mail.open.clone();
        drop(b);
        let again = reopen(&d);
        assert_eq!(again.open, before, "snapshot={snapshot}");
        assert_eq!(again.open["h"].phase.name(), "held");
        assert_eq!(again.next_due(), Some(T0 + LIMIT));
    }
}
