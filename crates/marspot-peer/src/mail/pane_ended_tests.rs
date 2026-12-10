//! A pane whose session the shell closed for good (a helper that exited,
//! ran out of time or reached its limit): what it never started on fails
//! at once and its sender hears, once.

use super::control::{self, Request};
use super::event::short;
use super::machine::{HAND_LIMIT, MINUTE, Phase, SECOND};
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
fn what_a_closed_pane_never_started_fails_at_once_and_its_sender_hears_once() {
    let mut t = T::new();
    t.send("q1", A, R, None);
    t.send("q2", A, R, None);
    t.handed("q2", "r1");
    t.send("q3", A, R, None);
    t.handed("q3", "r1");
    t.turn(R, "t1", &["q3"]);

    let out = ended(t.at(5 * SECOND), R);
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
    let again = ended(&mut t, R);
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
    let out = ended(&mut t, R);
    assert_eq!(t.phase("n1"), None, "failed");
    assert_eq!(told(&out, A).len(), 1, "its sender hears");
}
