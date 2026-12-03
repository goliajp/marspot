//! Messages for a pane whose hooks report no turns: a marspot-peer of
//! 0.23.0 or earlier beside a newer shell.

use super::event::Ev;
use super::machine::{HOUR, MAX_OPEN_PER_PANE, Phase};
use super::machine_tests::{A, R, T};
use super::step::Input;

/// Where a helper's notice comes from: an address, like a pane's.
const QUOTA: &str = "uds:/tmp/cc-socks/marspot-quota.sock";

fn silent() -> T {
    let mut t = T::new();
    t.go(Input::Silent(vec![R.into()]));
    t
}

/// A helper's notice was handed over again at every account switch, as
/// one the session before had not read.
#[test]
fn a_message_is_over_once_handed_and_the_next_session_does_not_get_it() {
    for from in [QUOTA, A] {
        let mut t = silent();
        t.send("n", from, R, None);
        t.handed("n", "r1");
        assert_eq!(t.phase("n"), None, "over");
        assert!(matches!(t.events.last().unwrap().ev, Ev::Lapsed));
        let out = t.go(Input::SessionChanged { pane: R.into(), session: "r2".into() });
        assert!(out.events.is_empty() && out.effects.is_empty(), "{out:?}");
        let out = t.go(Input::PaneClosed { pane: R.into() });
        assert!(out.events.is_empty() && out.effects.is_empty(), "nobody hears it was not delivered: {out:?}");
        assert!(t.mail.asked(from).to_json().contains("whether it was read is not known"));
    }
}

#[test]
fn one_not_handed_yet_is_still_tried_with_the_next_session() {
    let mut t = silent();
    t.send("q", A, R, None);
    t.go(Input::HandFailed { id: "q".into(), reason: "no such file".into() });
    let out = t.go(Input::SessionChanged { pane: R.into(), session: "r2".into() });
    assert!(out.events.iter().any(|e| matches!(e.ev, Ev::Attempt)), "{out:?}");
    t.handed("q", "r2");
    assert_eq!(t.phase("q"), None);
}

#[test]
fn nothing_piles_up_against_the_limit_of_open_messages() {
    let mut t = silent();
    for i in 0..=MAX_OPEN_PER_PANE {
        let id = format!("n{i}");
        assert!(t.send(&id, QUOTA, R, None).answer.is_some_and(|a| a.is_ok()));
        t.handed(&id, "r1");
    }
}

#[test]
fn an_answer_handed_to_a_silent_asker_ends_both() {
    let mut t = T::started();
    t.go(Input::Silent(vec![A.into()]));
    t.end(R, "t1", Some("x"));
    t.handed("gen-1", "a1");
    assert_eq!((t.phase("gen-1"), t.phase("q")), (None, None), "nothing stays open for a week");
    assert!(t.mail.asked(A).to_json().contains("answered, delivered to"));
}

/// The message process starts anew a day later, its limits due before it
/// is told which panes are silent.
#[test]
fn a_restart_a_day_later_finds_nothing_to_call_undelivered() {
    let mut t = silent();
    t.send("q", A, R, None);
    t.handed("q", "r1");
    t.mail.silent.clear();
    let out = t.at(25 * HOUR).go(Input::Tick);
    assert!(out.events.is_empty() && out.effects.is_empty(), "{out:?}");
}

/// What counts is who took it: an unread message handed to codex goes to
/// the silent agent that follows it in the pane.
#[test]
fn one_handed_before_the_pane_was_silent_is_handed_to_the_next_session() {
    let mut t = T::new();
    t.send("q", A, R, None);
    t.handed("q", "codex");
    t.go(Input::Silent(vec![R.into()]));
    assert_eq!(t.phase("q"), Some(Phase::Handed));
    let out = t.go(Input::SessionChanged { pane: R.into(), session: "claude".into() });
    assert!(out.events.iter().any(|e| matches!(e.ev, Ev::Rehand { .. })), "{out:?}");
    t.handed("q", "claude");
    assert_eq!(t.phase("q"), None);
}
