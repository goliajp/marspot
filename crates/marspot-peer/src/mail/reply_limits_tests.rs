//! The limits of the reply rules: which message is a reply, which
//! relay is labelled, and what a message naming an old question answers.

use super::asked::sent_text;
use super::event::{Ev, Event, How, Kind};
use super::machine::Phase;
use super::machine_tests::{A, R, T, accepted};
use super::reply_tests::{body, two_asked};
use super::step::{Input, Submit};

/// R answered A's question; A's turn u1 read the answer.
fn answer_read() -> T {
    let mut t = T::started();
    t.send("ans", R, A, None);
    t.end(R, "t1", Some("done"));
    t.handed("ans", "a1");
    t.turn(A, "u1", &["ans"]);
    t
}

fn owes(out: &super::step::Out) -> bool {
    match out.events.first().map(|e| &e.ev) {
        Some(Ev::Accepted { kind: Kind::Question, expect_reply, .. }) => *expect_reply,
        other => panic!("{other:?}"),
    }
}

/// The reply names what it replies to, and its sender reads that it
/// owes nothing and how to ask after all.
#[test]
fn a_reply_names_the_answer_and_its_sender_is_told_it_owes_nothing() {
    let mut t = answer_read();
    let out = t.send("thanks", A, R, None);
    let Some(Ev::Accepted { expect_reply: false, in_reply_to: Some(r), .. }) = out.events.first().map(|e| &e.ev) else { panic!("{out:?}") };
    assert_eq!(r, "ans");
    let status = t.mail.status("thanks").unwrap();
    assert!(status.contains("it owes no answer") && status.contains("send it again"), "{status}");
    let row = t.mail.asked(A);
    assert!(!super::asked::owes_of(&row, "thanks") && super::asked::owes_of(&row, "nope"));
    let told = sent_text("thanks", Some(&status), false, "asker#1001");
    assert!(told.contains("Nothing comes back") && !told.contains("Its answer comes back"), "{told}");
    let again = t.send("thanks2", A, R, None);
    assert!(owes(&again), "only the first message of the turn is the reply");
}

/// A turn of A after the one that read R's answer starts over: what A
/// sends then owes an answer, however it reads.
#[test]
fn a_message_from_a_later_turn_owes_an_answer() {
    let mut t = answer_read();
    t.end(A, "u1", Some("read it"));
    t.turn_mid(A, "u2", &[]);
    assert!(owes(&t.send("later", A, R, None)));
}

/// A message R sent asking for no answer is no answer to A: what A
/// writes back after reading it owes one.
#[test]
fn reading_a_message_that_asked_for_no_answer_makes_no_reply() {
    let mut t = T::new();
    t.go(Input::Submit(Submit { id: "fyi".into(), from: R.into(), to: A.into(), body: "fyi".into(), in_reply_to: None, expect_reply: false, name: None, refuse: None }));
    t.handed("fyi", "a1");
    t.turn(A, "u1", &["fyi"]);
    assert!(t.mail.replying.is_empty(), "{:?}", t.mail.replying);
    assert!(owes(&t.send("q", A, R, None)));
}

/// The relay is marked as one, so reading it is no reply even when the
/// questions it answered have left the record before it was read.
#[test]
fn a_relay_read_after_its_questions_lapsed_makes_no_reply() {
    let mut t = T::started();
    t.end(R, "t1", Some("relayed"));
    assert!(t.mail.open["gen-1"].relay);
    t.handed("gen-1", "a1");
    // q leaves the record before the relay is read
    let e = Event::new(1_700_000_001_000, "q", Ev::Lapsed);
    t.mail.apply(&e);
    t.events.push(e);
    assert_eq!(t.phase("q"), None);
    assert_eq!(t.phase("gen-1"), Some(Phase::Handed));
    t.turn(A, "u1", &["gen-1"]);
    assert!(t.mail.replying.is_empty(), "{:?}", t.mail.replying);
    assert!(owes(&t.send("q-next", A, R, None)));
}

/// R names an old question already answered: the message still answers
/// the question of A's R took up since, and that turn relays nothing.
#[test]
fn naming_an_answered_question_still_answers_the_open_ones() {
    let mut t = T::started();
    t.send("a1", R, A, Some("q"));
    t.end(R, "t1", None);
    t.send("q2", A, R, None);
    t.handed("q2", "r1");
    t.turn(R, "t2", &["q2"]);
    let out = t.send("more", R, A, Some("q"));
    assert_eq!(accepted(&out), [("more".to_string(), Kind::Answer)]);
    assert_eq!(t.answer_of("q2"), Some(("more".into(), How::Explicit)));
    assert!(accepted(&t.end(R, "t2", Some("x"))).is_empty(), "no second relay");
}

/// One question opened the turn, one was taken in mid-turn: the turn's
/// text answers the asker, so the one relay is not labelled.
#[test]
fn a_group_with_one_question_that_opened_the_turn_is_not_labelled() {
    let mut t = two_asked();
    let ids = vec!["q-earlier1".to_string(), "q-later222".to_string()];
    t.go(Input::TurnStarted { pane: R.into(), turn: "t1".into(), ids, opened: vec!["q-later222".into()] });
    assert_eq!((t.mail.open["q-earlier1"].opened, t.mail.open["q-later222"].opened), (Some(false), Some(true)));
    let out = t.end(R, "t1", Some("both"));
    let b = body(&out, "gen-1");
    assert!(b.starts_with("(Relayed by marspot:") && b.contains("q-earlie, q-later2"), "{b}");
}

/// A start from a record written before reporters said whether a message
/// opened its turn: unknown, so the relay is not labelled.
#[test]
fn a_start_that_cannot_say_whether_it_opened_the_turn_is_not_labelled() {
    let mut t = T::new();
    t.send("q", A, R, None);
    t.handed("q", "r1");
    let e = Event::parse(r#"{"v":1,"at":1700000000000,"id":"q","ev":"started","turn":"t1"}"#).unwrap();
    t.mail.apply(&e);
    t.events.push(e);
    assert_eq!(t.mail.open["q"].opened, None);
    let out = t.end(R, "t1", Some("old"));
    assert!(body(&out, "gen-1").starts_with("(Relayed by marspot:"));
}
