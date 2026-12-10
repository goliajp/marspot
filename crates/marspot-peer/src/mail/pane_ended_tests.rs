//! A pane whose session the shell closed for good (a helper that exited,
//! ran out of time or reached its limit): what it never started on fails
//! once a turn start reported late can no longer come, and its sender
//! hears, once.

use super::control::{self, Request};
use super::event::short;
use super::machine::{ENDED_GRACE, HAND_LIMIT, MINUTE, Phase, SECOND};
use super::machine_tests::{A, R, T, delivers};
use super::step::{Input, Out};

fn ended(t: &mut T, pane: &str) -> Out {
    let line = format!(r#"{{"op":"report","input":"pane_ended","pane":"{pane}"}}"#);
    let Ok(Request::Step(input)) = control::parse(&line) else { panic!("not a report: {line}") };
    t.go(input)
}

/// The texts of the notices `out` hands to `pane`.
fn told(out: &Out, pane: &str) -> Vec<String> {
    delivers(out).into_iter().filter(|(_, p, _)| p == pane).map(|(id, ..)| out.bodies.iter().find(|(b, _)| *b == id).expect("its text").1.clone()).collect()
}

#[test]
fn what_a_closed_pane_never_started_fails_after_the_grace_and_its_sender_hears_once() {
    let mut t = T::new();
    t.send("q1", A, R, None);
    t.send("q2", A, R, None);
    t.handed("q2", "r1");
    t.send("q3", A, R, None);
    t.handed("q3", "r1");
    t.turn(R, "t1", &["q3"]);

    let first = ended(t.at(5 * SECOND), R);
    assert!(told(&first, A).is_empty(), "not before a late turn start could come");
    assert_eq!(t.mail.next_due(), Some(t.mail.panes[R].ended.unwrap()), "the message process wakes for it");
    let out = t.at(5 * SECOND + ENDED_GRACE).go(Input::Tick);
    assert_eq!(t.phase("q1"), None, "accepted, not handed: failed");
    assert_eq!(t.phase("q2"), None, "handed, not started: failed");
    assert_eq!(t.phase("q3"), Some(Phase::Started), "a turn took it up: left to the turn's end");
    let to_a = told(&out, A);
    assert_eq!(to_a.len(), 2, "the sender hears of each: {to_a:?}");
    for id in ["q1", "q2"] {
        assert!(to_a.iter().any(|x| x.contains(short(id)) && x.contains("failed")), "{id}: {to_a:?}");
    }
    assert!(told(&out, R).is_empty(), "nothing is handed to the closed pane");

    let late = t.at(HAND_LIMIT + MINUTE).go(Input::Tick);
    assert!(told(&late, A).is_empty(), "not again when the time to hand it over is up: {late:?}");
    ended(&mut t, R);
    let again = t.at(HAND_LIMIT + MINUTE + ENDED_GRACE).go(Input::Tick);
    assert!(told(&again, A).is_empty(), "not again when told twice");
    let closed = t.go(Input::PaneClosed { pane: R.into() });
    let to_a = told(&closed, A);
    assert_eq!(to_a.len(), 1, "the pane's close fails only what was started: {to_a:?}");
    assert!(to_a[0].contains(short("q3")), "{to_a:?}");
}

/// A message held for the pane's next turn is not started either.
#[test]
fn a_message_held_for_a_closed_pane_fails_too() {
    let mut t = T::new();
    t.go(Input::Submit(super::step::Submit {
        id: "n1".into(),
        from: A.into(),
        to: R.into(),
        body: "marspot-expect-reply: no\nfyi".into(),
        in_reply_to: None,
        expect_reply: false,
        name: None,
        refuse: None,
    }));
    assert_eq!(t.phase("n1"), Some(Phase::Held));
    ended(&mut t, R);
    let out = t.at(ENDED_GRACE).go(Input::Tick);
    assert_eq!(t.phase("n1"), None, "failed");
    assert_eq!(told(&out, A).len(), 1, "its sender hears");
}

/// The report that a turn took a message up comes from another process
/// than the report that the pane ended (the shell's codex worker, an
/// agent's hook) and may reach the message process after it: a message
/// a turn took up is not failed for that.
#[test]
fn a_turn_start_reported_after_the_pane_ended_still_counts() {
    let mut t = T::new();
    t.send("q1", A, R, None);
    t.send("q2", A, R, None);
    t.handed("q2", "r1");

    let out = ended(t.at(SECOND), R);
    assert!(told(&out, A).is_empty(), "nobody is told before a late turn start could come: {out:?}");
    t.at(2 * SECOND).turn(R, "t1", &["q2"]);
    assert_eq!(t.phase("q2"), Some(Phase::Started), "taken up after all");

    let late = t.at(SECOND + ENDED_GRACE).go(Input::Tick);
    assert_eq!(t.phase("q1"), None, "never taken up: failed");
    assert_eq!(t.phase("q2"), Some(Phase::Started), "taken up: left to the turn's end");
    let to_a = told(&late, A);
    assert_eq!(to_a.len(), 1, "only q1's sender hears: {to_a:?}");
    assert!(to_a[0].contains(short("q1")) && to_a[0].contains("failed"), "{to_a:?}");
}
