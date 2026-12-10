//! An asker's pane that closes before its answer reaches it: a turn's
//! text marspot relays is dropped without a word to anyone; a message
//! an agent sent itself still fails to its sender.

use super::event::{Ev, Kind};
use super::machine::Phase;
use super::machine_tests::{A, R, T, accepted, delivers};
use super::step::{Effect, Input, Out, Submit};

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

/// A turn's text the shell relays itself (a Codex pane's fallback): a
/// frame from R's address marked with marspot's relay plugin.
fn relayed_frame(id: &str) -> Input {
    use crate::envelope::{self, Header};
    use crate::frame::{self, Priority};
    let h = Header { from: "uds:/tmp/cc-socks/mp-abcdef-22.sock".into(), from_name: Some(R.into()), from_mode: None };
    let content = envelope::encode_from_plugin(&h, Some(super::letter::RELAY_PLUGIN), "marspot-expect-reply: no\n(Relayed by marspot)\n\nthe answer");
    let body = frame::user_line(&content, "uds:/tmp/cc-socks/mp-abcdef-22.sock", Priority::Next, id);
    Input::Submit(Submit { id: id.into(), from: R.into(), to: A.into(), body, in_reply_to: None, expect_reply: false, name: None, refuse: None })
}

/// The shell's relayed frame for A, as a message of its own and as the
/// answer to A's open question, fails untold when A's pane closes.
#[test]
fn a_frame_the_shell_relayed_to_a_pane_that_closed_is_dropped_untold() {
    for asked in [false, true] {
        let mut t = if asked { T::started() } else { T::new() };
        let out = t.go(relayed_frame("r-1"));
        let kind = if asked { Kind::Answer } else { Kind::Question };
        assert_eq!(accepted(&out), [("r-1".to_string(), kind)], "asked={asked}");
        let m = &t.mail.open["r-1"];
        assert!(m.shell_relay && !m.relay, "asked={asked}");
        let out = t.go(Input::PaneClosed { pane: A.into() });
        assert!(failed(&out, "r-1"), "asked={asked}: {out:?}");
        assert!(accepted(&out).is_empty() && delivers(&out).is_empty() && !shown(&out), "asked={asked}: {out:?}");
    }
    let mut t = T::new();
    t.send("p", R, A, None);
    assert!(!t.mail.open["p"].relay && !t.mail.open["p"].shell_relay, "what R sent itself is no relay");
}

/// The shell's relayed frame counts as R's for replies: what A writes
/// R in the turn that took it up is a reply that owes nothing, as after
/// any answer R sent itself.
#[test]
fn a_frame_the_shell_relayed_keeps_reply_tracking_as_rs_own() {
    let mut t = T::started();
    let out = t.go(relayed_frame("r-1"));
    assert_eq!(accepted(&out), [("r-1".to_string(), Kind::Answer)]);
    t.handed("r-1", "a1");
    t.turn(A, "u1", &["r-1"]);
    let out = t.send("thanks", A, R, None);
    let Some(Ev::Accepted { kind: Kind::Question, expect_reply: false, in_reply_to: Some(r), .. }) = out.events.first().map(|e| &e.ev) else { panic!("{out:?}") };
    assert_eq!(r, "r-1");
}

/// A shell-relayed frame stays one across a restart: its mark is in the
/// record's accepted line and in the snapshot, and read back from both.
#[test]
fn a_shell_relayed_frame_keeps_its_mark_across_the_record_and_the_snapshot() {
    let mut t = T::new();
    let out = t.go(relayed_frame("r-1"));
    let line = out.events.iter().find(|e| matches!(e.ev, Ev::Accepted { .. })).expect("accepted").to_line();
    assert!(matches!(super::event::Event::parse(&line).unwrap().ev, Ev::Accepted { shell_relay: true, relay: false, .. }), "{line}");
    let d = std::env::temp_dir().join(format!("mail-shell-relay-{}", crate::rand::hex(6)));
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("20261210.log"), "").unwrap();
    super::snapshot::save(&d, &t.mail, "20261210", 0).unwrap();
    let (taken, ..) = super::snapshot::load(&d, &["20261210".to_string()]).expect("loads");
    assert!(taken.open["r-1"].shell_relay && !taken.open["r-1"].relay);
    std::fs::remove_dir_all(&d).unwrap();
}
