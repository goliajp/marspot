//! An asker's pane that closes before its answer reaches it: a turn's
//! text marspot relays is dropped without a word to anyone; a message
//! an agent sent itself still fails to its sender.

use super::event::{Ev, Kind};
use super::machine::Phase;
use super::machine_tests::{A, R, T, accepted, delivers};
use super::step::{Effect, Input, Out};

fn failed(out: &Out, id: &str) -> bool {
    out.events.iter().any(|e| e.id == id && matches!(e.ev, Ev::Failed { .. }))
}

fn shown(out: &Out) -> bool {
    out.effects.iter().any(|e| matches!(e, Effect::Show { .. }))
}

/// R's turn stops A's pane (a helper it ran) and ends: its text is
/// relayed to A, whose address is gone, and the close is heard after.
#[test]
fn a_relayed_text_for_a_pane_its_turn_closed_is_dropped_untold() {
    let mut t = T::started();
    let out = t.end(R, "t1", Some("done, stopping you"));
    assert_eq!(delivers(&out), [("gen-1".to_string(), A.to_string(), None)]);
    t.go(Input::HandFailed { id: "gen-1".into(), reason: "no such file".into() });
    let out = t.go(Input::PaneClosed { pane: A.into() });
    assert!(failed(&out, "gen-1") && failed(&out, "q"), "{out:?}");
    assert_eq!((t.phase("q"), t.phase("gen-1")), (None, None));
    assert!(accepted(&out).is_empty(), "no notice: {out:?}");
    assert!(delivers(&out).is_empty() && !shown(&out), "{out:?}");
}

/// The close heard while the turn still runs: there is nothing to relay.
#[test]
fn a_turn_ending_after_its_askers_pane_closed_relays_nothing() {
    let mut t = T::started();
    let out = t.go(Input::PaneClosed { pane: A.into() });
    assert!(failed(&out, "q") && accepted(&out).is_empty() && !shown(&out), "{out:?}");
    let out = t.end(R, "t1", Some("done"));
    assert!(out.events.is_empty() && out.effects.is_empty(), "{out:?}");
}

/// A's pane goes on its own after the relayed text was handed to its
/// session but before it was read.
#[test]
fn a_relayed_text_handed_to_a_pane_that_then_closed_is_dropped_untold() {
    let mut t = T::started();
    t.end(R, "t1", Some("the answer"));
    t.handed("gen-1", "a1");
    assert_eq!(t.phase("q"), Some(Phase::HandedBack));
    let out = t.go(Input::PaneClosed { pane: A.into() });
    assert!(failed(&out, "gen-1") && failed(&out, "q"), "{out:?}");
    assert!(accepted(&out).is_empty() && delivers(&out).is_empty() && !shown(&out), "{out:?}");
    assert!(t.mail.open.is_empty());
}

/// What R sent itself, an answer or a new question, fails to R when
/// A's pane closes before it gets there.
#[test]
fn a_message_sent_to_a_pane_that_closed_still_fails_to_its_sender() {
    let mut t = T::started();
    let out = t.send("a", R, A, None);
    assert_eq!(accepted(&out), [("a".to_string(), Kind::Answer)]);
    let out = t.go(Input::PaneClosed { pane: A.into() });
    assert!(failed(&out, "a") && failed(&out, "q"), "{out:?}");
    assert!(out.effects.iter().any(|e| matches!(e, Effect::Show { pane, .. } if pane == R)), "{out:?}");
    assert!(delivers(&out).iter().any(|(_, p, _)| p == R), "a notice for the sender: {out:?}");
    assert!(accepted(&out).iter().all(|(_, k)| *k == Kind::Notice));

    let mut t = T::new();
    t.send("q2", R, A, None);
    let out = t.go(Input::PaneClosed { pane: A.into() });
    assert!(failed(&out, "q2"), "{out:?}");
    let notices = accepted(&out);
    assert!(notices.len() == 1 && notices[0].1 == Kind::Notice, "{out:?}");
    assert!(delivers(&out).iter().any(|(id, p, _)| p == R && *id == notices[0].0), "{out:?}");
}
