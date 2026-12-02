//! Which message answers which: one relay per turn per asker, one
//! message to the asker answering all it was asked so far, and replies
//! that owe nothing.

use super::event::{Ev, How, Kind};
use super::machine::Phase;
use super::machine_tests::{A, R, T, accepted, delivers};
use super::step::Input;

pub(super) fn body(out: &super::step::Out, id: &str) -> String {
    let (_, line) = out.bodies.iter().find(|(i, _)| i == id).expect("a body");
    let Ok(crate::frame::Inbound::User(f)) = crate::frame::parse_line(line.trim_end()) else { panic!("a frame") };
    crate::envelope::parse(&f.content).unwrap().body
}

/// Two questions from one asker, both handed to R.
pub(super) fn two_asked() -> T {
    let mut t = T::new();
    t.send("q-earlier1", A, R, None);
    t.send("q-later222", A, R, None);
    t.handed("q-earlier1", "r1");
    t.handed("q-later222", "r1");
    t
}

#[test]
fn two_questions_taken_up_in_one_turn_get_one_relay_naming_both() {
    let mut t = two_asked();
    t.turn(R, "t1", &["q-earlier1", "q-later222"]);
    let out = t.end(R, "t1", Some("both done"));
    assert_eq!(accepted(&out), [("gen-1".to_string(), Kind::Answer)], "one relay: {out:?}");
    assert_eq!(delivers(&out), [("gen-1".to_string(), A.to_string(), None)]);
    let b = body(&out, "gen-1");
    assert!(b.contains("q-earlie, q-later2") && b.contains("marspot-in-reply-to: q-earlier1") && b.ends_with("\n\nboth done"), "{b}");
    assert!(b.starts_with("(Relayed by marspot:"), "they started the turn: {b}");
    for q in ["q-earlier1", "q-later222"] {
        assert_eq!(t.answer_of(q), Some(("gen-1".into(), How::Relay)));
    }
    t.handed("gen-1", "a1");
    assert_eq!((t.phase("q-earlier1"), t.phase("q-later222")), (Some(Phase::HandedBack), Some(Phase::HandedBack)));
    t.turn(A, "u1", &["gen-1"]);
    assert!(t.mail.open.is_empty(), "both read: {:?}", t.mail.open);
}

#[test]
fn askers_get_one_relay_each() {
    let mut t = T::new();
    t.send("q-a", A, R, None);
    t.send("q-b", "other#3003", R, None);
    t.handed("q-a", "r1");
    t.handed("q-b", "r1");
    t.turn(R, "t1", &["q-a", "q-b"]);
    let out = t.end(R, "t1", Some("x"));
    let to: Vec<String> = delivers(&out).into_iter().map(|d| d.1).collect();
    assert_eq!(to, [A.to_string(), "other#3003".to_string()]);
}

/// The field case: R answered both questions in one message naming the
/// later one, in a turn its own person started; the earlier one is
/// answered by it too, and the turn's text goes nowhere.
#[test]
fn a_message_naming_the_later_question_answers_the_earlier_one_too() {
    let mut t = two_asked();
    t.turn_mid(R, "t1", &["q-earlier1", "q-later222"]);
    let out = t.send("ans", R, A, Some("q-later222"));
    assert_eq!(accepted(&out), [("ans".to_string(), Kind::Answer)]);
    for q in ["q-earlier1", "q-later222"] {
        assert_eq!(t.answer_of(q), Some(("ans".into(), How::Explicit)), "{q}");
    }
    let out = t.end(R, "t1", Some("note for my own person"));
    assert!(accepted(&out).is_empty(), "nothing relayed: {out:?}");
    t.handed("ans", "a1");
    t.turn(A, "u1", &["ans"]);
    assert!(t.mail.open.is_empty(), "both read");
}

#[test]
fn a_message_in_the_turn_answers_every_question_already_taken_up() {
    let mut t = two_asked();
    t.turn(R, "t1", &["q-earlier1"]);
    t.end(R, "t1", Some("first"));
    t.send("q-third333", A, R, None);
    t.handed("q-third333", "r1");
    t.turn(R, "t2", &["q-later222"]);
    let out = t.send("ans", R, A, None);
    let answered: Vec<String> = out.events.iter().filter(|e| matches!(e.ev, Ev::Answered { .. })).map(|e| e.id.clone()).collect();
    assert_eq!(answered, ["q-later222"], "the relayed one is done; the one not yet taken up waits for its turn");
    assert_eq!(t.phase("q-third333"), Some(Phase::Handed));
}

/// The field case: after R's answer, A's thanks reaches R but owes
/// nothing, so R's next turn text is not sent back as its answer.
#[test]
fn an_acknowledgement_owes_no_answer_and_is_never_relayed_to() {
    let mut t = T::started();
    t.send("ans", R, A, None);
    t.end(R, "t1", Some("done"));
    t.handed("ans", "a1");
    t.turn(A, "u1", &["ans"]);
    let out = t.send("thanks", A, R, None);
    let Some(Ev::Accepted { kind: Kind::Question, expect_reply: false, .. }) = out.events.first().map(|e| &e.ev) else { panic!("{out:?}") };
    assert_eq!(delivers(&out).len(), 1, "it is still delivered");
    t.handed("thanks", "r1");
    t.turn_mid(R, "t2", &["thanks"]);
    let out = t.end(R, "t2", Some("for my own person"));
    assert!(accepted(&out).is_empty(), "no relay: {out:?}");
    assert!(t.mail.open.is_empty());
    let out = t.send("q-new", A, R, None);
    assert!(matches!(out.events.first().map(|e| &e.ev), Some(Ev::Accepted { expect_reply: true, .. })), "once A wrote back, a new message owes again");
}

/// A relayed turn text is marspot's, not R writing to A: the question
/// A sends after reading it owes an answer and gets its own relay.
#[test]
fn a_question_after_reading_a_relayed_answer_owes_an_answer() {
    let mut t = T::started();
    t.end(R, "t1", Some("first answer"));
    t.handed("gen-1", "a1");
    t.turn(A, "u1", &["gen-1"]);
    assert!(t.mail.replying.is_empty(), "{:?}", t.mail.replying);
    let out = t.send("q-next", A, R, None);
    assert!(matches!(out.events.first().map(|e| &e.ev), Some(Ev::Accepted { expect_reply: true, .. })), "{out:?}");
    t.handed("q-next", "r1");
    t.turn(R, "t2", &["q-next"]);
    let out = t.end(R, "t2", Some("second answer"));
    assert_eq!(accepted(&out), [("gen-2".to_string(), Kind::Answer)]);
}

#[test]
fn a_message_before_taking_anything_up_owes_an_answer() {
    let mut t = T::new();
    t.send("ans", R, A, None);
    t.handed("ans", "a1");
    let out = t.send("q", A, R, None);
    assert!(matches!(out.events.first().map(|e| &e.ev), Some(Ev::Accepted { expect_reply: true, .. })), "A has not read R's message yet");
}

#[test]
fn turn_text_for_a_question_taken_in_mid_turn_is_labelled() {
    let mut t = T::new();
    t.send("q-mid12345", A, R, None);
    t.handed("q-mid12345", "r1");
    t.turn_mid(R, "t1", &["q-mid12345"]);
    let out = t.end(R, "t1", Some("summary for my person"));
    let b = body(&out, "gen-1");
    assert!(b.starts_with("(marspot: turn text, not an answer:") && b.ends_with("\n\nsummary for my person"), "{b}");
    assert!(t.mail.open["q-mid12345"].phase == Phase::Answered);
}

#[test]
fn a_relayed_answer_for_two_that_cannot_reach_the_asker_fails_both() {
    let mut t = two_asked();
    t.turn(R, "t1", &["q-earlier1", "q-later222"]);
    t.end(R, "t1", Some("x"));
    let out = t.go(Input::PaneClosed { pane: A.into() });
    let failed: Vec<String> = out.events.iter().filter(|e| matches!(e.ev, Ev::Failed { .. })).map(|e| e.id.clone()).collect();
    assert!(failed.contains(&"q-earlier1".to_string()) && failed.contains(&"q-later222".to_string()) && failed.contains(&"gen-1".to_string()), "{failed:?}");
    assert!(t.mail.open.values().all(|m| m.kind == Kind::Notice), "{:?}", t.mail.open);
}

#[test]
fn replies_owed_survive_a_snapshot() {
    let mut t = T::started();
    t.send("ans", R, A, None);
    t.handed("ans", "a1");
    t.turn(A, "u1", &["ans"]);
    assert_eq!(t.mail.replying.len(), 1);
    let d = std::env::temp_dir().join(format!("mail-reply-{}", crate::rand::hex(6)));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("20261202.log"), "").unwrap();
    super::snapshot::save(&d, &t.mail, "20261202", 0).unwrap();
    let (taken, ..) = super::snapshot::load(&d, &["20261202".to_string()]).expect("loads");
    assert_eq!((taken.open, taken.replying), (t.mail.open.clone(), t.mail.replying.clone()));
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_second_answer_to_an_answered_question_is_a_followup() {
    let mut t = T::started();
    t.send("a", R, A, None);
    let out = t.send("b", R, A, Some("q"));
    assert_eq!(accepted(&out), [("b".to_string(), Kind::Followup)]);
    assert_eq!(t.answer_of("q"), Some(("a".into(), How::Explicit)));
    assert!(delivers(&out)[0].2.as_deref().is_some_and(|n| n.contains("follow-up")));
}

#[test]
fn an_answer_after_the_relay_is_a_followup() {
    let mut t = T::started();
    t.end(R, "t1", Some("relayed"));
    t.turn(R, "t2", &[]);
    let out = t.send("late", R, A, None);
    assert_eq!(accepted(&out), [("late".to_string(), Kind::Followup)]);
    assert_eq!(t.answer_of("q"), Some(("gen-1".into(), How::Relay)));
}
