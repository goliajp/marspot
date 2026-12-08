//! A message R sends A while R's relayed turn text still waits to be
//! read by A: a new question owes its answer like any other, and both
//! sides closing their turns with text alone stops after the relays owed.

use super::event::{Ev, How, Kind};
use super::machine_tests::{A, R, T, accepted, delivers};
use super::step::Out;

/// R's turn t1 ended with text relayed to A as `gen-1`; A holds it unread.
fn relayed_unread() -> T {
    let mut t = T::started();
    let out = t.end(R, "t1", Some("ok"));
    assert_eq!(accepted(&out), [("gen-1".to_string(), Kind::Answer)]);
    t.handed("gen-1", "a1");
    t
}

fn first_accepted(out: &Out) -> (Kind, bool, Option<String>) {
    match out.events.first().map(|e| &e.ev) {
        Some(Ev::Accepted { kind, expect_reply, in_reply_to, .. }) => (*kind, *expect_reply, in_reply_to.clone()),
        other => panic!("{other:?}"),
    }
}

/// The field case: R asks A something new before A read R's relayed
/// answer, and A answers only with its turn's closing text.
#[test]
fn a_new_question_before_the_relay_is_read_owes_an_answer() {
    let mut t = relayed_unread();
    t.turn_mid(R, "t2", &[]);
    let out = t.send("qb", R, A, None);
    assert_eq!(first_accepted(&out), (Kind::Question, true, None), "{out:?}");
    assert!(delivers(&out)[0].2.is_none(), "not said to be a follow-up: {out:?}");
    t.handed("qb", "a1");
    t.turn(A, "u1", &["gen-1", "qb"]);
    let out = t.end(A, "u1", Some("the answer to qb"));
    assert_eq!(accepted(&out), [("gen-2".to_string(), Kind::Answer)], "{out:?}");
    assert_eq!(delivers(&out)[0].1, R);
    assert_eq!(t.answer_of("qb"), Some(("gen-2".into(), How::Relay)));
}

/// What R sends naming the question it already answered stays a
/// follow-up that owes nothing.
#[test]
fn a_late_word_naming_the_answered_question_is_a_followup() {
    let mut t = relayed_unread();
    t.turn_mid(R, "t2", &[]);
    let out = t.send("late", R, A, Some("q"));
    assert_eq!(first_accepted(&out), (Kind::Followup, false, Some("q".into())));
    assert_eq!(t.answer_of("q"), Some(("gen-1".into(), How::Relay)));
}

/// Both sides keep ending their turns with text only, each turn taking
/// up all that reached it: the relays stop once nothing is owed.
#[test]
fn both_sides_closing_with_text_relay_a_bounded_number_of_times() {
    let mut t = relayed_unread();
    t.turn_mid(R, "t2", &[]);
    t.send("qb", R, A, None);
    t.handed("qb", "a1");
    t.end(R, "t2", Some("asked"));
    let mut waiting: Vec<(String, String)> = vec![(A.into(), "gen-1".into()), (A.into(), "qb".into())];
    let mut relays = 0;
    for round in 0..8 {
        for pane in [A, R] {
            let ids: Vec<String> = waiting.iter().filter(|(p, _)| p == pane).map(|(_, id)| id.clone()).collect();
            waiting.retain(|(p, _)| p != pane);
            let turn = format!("{pane}-{round}");
            let refs: Vec<&str> = ids.iter().map(String::as_str).collect();
            t.turn(pane, &turn, &refs);
            let out = t.end(pane, &turn, Some("closing text"));
            relays += accepted(&out).len();
            for (id, to, _) in delivers(&out) {
                t.handed(&id, if to == A { "a1" } else { "r1" });
                waiting.push((to, id));
            }
        }
    }
    assert_eq!(relays, 1, "only qb's answer is relayed");
    assert!(waiting.is_empty(), "{waiting:?}");
    assert!(t.mail.open.is_empty(), "{:?}", t.mail.open);
}
