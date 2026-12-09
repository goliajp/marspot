//! The state machine, row by row: a run of observations, and the state,
//! events and effects it must leave.  Every run is also replayed from
//! its own events into an empty state, which must come out the same.

use super::event::{Ev, Event, How, Kind, Ms};
use super::machine::{HOUR, MAX_OPEN_PER_PANE, MINUTE, Mail, Phase, SECOND};
use super::step::{Effect, Input, Out, Submit};

pub(super) const A: &str = "asker#1001";
pub(super) const R: &str = "worker#2002";
const T0: Ms = 1_700_000_000_000;

pub(super) struct T {
    pub mail: Mail,
    now: Ms,
    n: u32,
    pub events: Vec<Event>,
}

impl T {
    pub(super) fn new() -> T {
        T { mail: Mail::default(), now: T0, n: 0, events: Vec::new() }
    }

    pub(super) fn go(&mut self, input: Input) -> Out {
        let n = &mut self.n;
        let mut new_id = || {
            *n += 1;
            format!("gen-{n}")
        };
        let out = self.mail.step(input, self.now, &mut new_id);
        self.events.extend(out.events.iter().cloned());
        let mut again = Mail::default();
        for e in &self.events {
            again.apply(e);
        }
        assert_eq!(again.open, self.mail.open, "replaying the events gives the same state");
        assert_eq!(again.replying, self.mail.replying, "and the same replies owed");
        out
    }

    pub(super) fn at(&mut self, ms: Ms) -> &mut T {
        self.now = T0 + ms;
        self
    }

    pub(super) fn send(&mut self, id: &str, from: &str, to: &str, in_reply_to: Option<&str>) -> Out {
        self.go(Input::Submit(Submit {
            id: id.into(),
            from: from.into(),
            to: to.into(),
            body: format!("text of {id}"),
            in_reply_to: in_reply_to.map(Into::into),
            expect_reply: true,
            name: None, refuse: None,
        }))
    }

    pub(super) fn handed(&mut self, id: &str, session: &str) -> Out {
        self.go(Input::HandOk { id: id.into(), session: session.into() })
    }

    /// A turn that took up `ids`, all of which started it.
    pub(super) fn turn(&mut self, pane: &str, turn: &str, ids: &[&str]) -> Out {
        let ids: Vec<String> = ids.iter().map(|s| s.to_string()).collect();
        self.go(Input::TurnStarted { pane: pane.into(), turn: turn.into(), ids: ids.clone(), opened: ids })
    }

    /// A turn already under way that took `ids` in.
    pub(super) fn turn_mid(&mut self, pane: &str, turn: &str, ids: &[&str]) -> Out {
        self.go(Input::TurnStarted { pane: pane.into(), turn: turn.into(), ids: ids.iter().map(|s| s.to_string()).collect(), opened: Vec::new() })
    }

    pub(super) fn end(&mut self, pane: &str, turn: &str, text: Option<&str>) -> Out {
        self.go(Input::TurnEnded { pane: pane.into(), turn: turn.into(), text: text.map(Into::into), who: None })
    }

    pub(super) fn phase(&self, id: &str) -> Option<Phase> {
        self.mail.open.get(id).map(|m| m.phase)
    }

    pub(super) fn answer_of(&self, id: &str) -> Option<(String, How)> {
        self.mail.open.get(id).and_then(|m| m.answer.clone())
    }

    /// A question from A to R, handed and taken up in turn t1.
    pub(super) fn started() -> T {
        let mut t = T::new();
        t.send("q", A, R, None);
        t.handed("q", "r1");
        t.turn(R, "t1", &["q"]);
        assert_eq!(t.phase("q"), Some(Phase::Started));
        t
    }
}

pub(super) fn accepted(out: &Out) -> Vec<(String, Kind)> {
    out.events
        .iter()
        .filter_map(|e| match &e.ev {
            Ev::Accepted { kind, .. } => Some((e.id.clone(), *kind)),
            _ => None,
        })
        .collect()
}

pub(super) fn delivers(out: &Out) -> Vec<(String, String, Option<String>)> {
    out.effects
        .iter()
        .filter_map(|e| match e {
            Effect::Deliver { id, pane, note } => Some((id.clone(), pane.clone(), note.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn an_answer_sent_in_the_turn_is_the_answer_and_the_turn_end_sends_none() {
    let mut t = T::started();
    let out = t.send("a", R, A, None);
    assert_eq!(accepted(&out), [("a".to_string(), Kind::Answer)]);
    assert_eq!(t.answer_of("q"), Some(("a".into(), How::Explicit)));
    let out = t.end(R, "t1", Some("done"));
    assert!(accepted(&out).is_empty(), "no relay after an answer: {out:?}");
    assert_eq!(t.answer_of("q"), Some(("a".into(), How::Explicit)));
}

#[test]
fn a_turn_that_ends_without_an_answer_sends_its_last_text_back() {
    let mut t = T::started();
    let out = t.end(R, "t1", Some("the answer"));
    assert_eq!(accepted(&out), [("gen-1".to_string(), Kind::Answer)]);
    assert_eq!(out.bodies[0].0, "gen-1");
    let Ok(crate::frame::Inbound::User(f)) = crate::frame::parse_line(out.bodies[0].1.trim_end()) else { panic!("a frame") };
    let p = crate::envelope::parse(&f.content).unwrap();
    assert!(p.body.ends_with("\n\nthe answer") && p.body.contains("marspot-in-reply-to: q"), "{}", p.body);
    assert_eq!(p.from_plugin.as_deref(), Some(super::letter::RELAY_PLUGIN), "an answer owes none");
    assert_eq!(t.answer_of("q"), Some(("gen-1".into(), How::Relay)));
    assert_eq!(delivers(&out), [("gen-1".to_string(), A.to_string(), None)]);
}

#[test]
fn a_turn_with_no_text_sends_a_notice_saying_so() {
    let mut t = T::started();
    let out = t.end(R, "t1", Some("  \n"));
    assert_eq!(t.answer_of("q"), Some(("gen-1".into(), How::Notice)));
    assert!(out.bodies[0].1.contains("without a text answer"), "{:?}", out.bodies);
}

#[test]
fn an_answer_goes_to_the_askers_pane_whatever_session_runs_there() {
    let mut t = T::started();
    t.end(R, "t1", Some("x"));
    t.go(Input::HandFailed { id: "gen-1".into(), reason: "no such file".into() });
    let out = t.go(Input::SessionChanged { pane: A.into(), session: "a2".into() });
    assert_eq!(delivers(&out), [("gen-1".to_string(), A.to_string(), None)], "the pane, not a session, at once");
    assert!(delivers(&t.at(3 * SECOND).go(Input::Tick)).is_empty(), "an attempt is under way");
    t.handed("gen-1", "a2");
    assert_eq!(t.phase("q"), Some(Phase::HandedBack));
    // the session it was handed to goes before reading it
    let out = t.go(Input::SessionChanged { pane: A.into(), session: "a3".into() });
    assert_eq!(delivers(&out).len(), 1);
    assert_eq!(delivers(&out)[0].1, A);
}

#[test]
fn the_askers_pane_closing_fails_the_answer_and_tells_the_recipient() {
    let mut t = T::started();
    t.end(R, "t1", Some("x"));
    let out = t.go(Input::PaneClosed { pane: A.into() });
    assert_eq!(t.phase("q"), None, "closed");
    assert!(out.events.iter().any(|e| e.id == "q" && matches!(e.ev, Ev::Failed { .. })));
    assert!(out.effects.iter().any(|e| matches!(e, Effect::Show { pane, .. } if pane == R)));
    assert!(delivers(&out).iter().any(|(_, p, _)| p == R), "a notice for the recipient: {out:?}");
    assert!(accepted(&out).iter().all(|(_, k)| *k == Kind::Notice));
}

#[test]
fn a_session_that_goes_before_taking_it_up_has_it_handed_to_the_next() {
    let mut t = T::new();
    t.send("q", A, R, None);
    t.handed("q", "r1");
    let out = t.go(Input::SessionChanged { pane: R.into(), session: "r2".into() });
    let d = delivers(&out);
    assert_eq!(d.len(), 1);
    assert!(d[0].2.as_deref().is_some_and(|n| n.contains("stopped before reading")), "{d:?}");
    t.handed("q", "r2");
    assert_eq!(t.mail.open["q"].session.as_deref(), Some("r2"));
}

#[test]
fn a_session_that_goes_mid_turn_is_asked_about_and_found_it_is_not_sent_again() {
    let mut t = T::started();
    let out = t.go(Input::SessionChanged { pane: R.into(), session: "r2".into() });
    assert!(matches!(&out.effects[..], [Effect::Lookup { id, .. }] if id == "q"));
    let out = t.go(Input::Lookup { id: "q".into(), found: true, session: Some("r2".into()) });
    assert!(out.events.is_empty() && out.effects.is_empty());
    assert_eq!(t.phase("q"), Some(Phase::Started));
    let out = t.go(Input::Lookup { id: "q".into(), found: false, session: Some("r2".into()) });
    assert_eq!(delivers(&out).len(), 1, "not found: handed again");
}

#[test]
fn a_new_session_does_not_inherit_the_busy_time_of_the_one_before() {
    let mut t = T::started();
    assert_eq!(t.mail.panes[R].busy_since, Some(T0));
    t.at(2 * HOUR).go(Input::SessionChanged { pane: R.into(), session: "r2".into() });
    assert_eq!(t.mail.panes[R], Default::default(), "the stopped session's turn is gone");
    t.at(3 * HOUR).turn(R, "t2", &[]);
    assert_eq!(t.mail.panes[R].busy_since, Some(T0 + 3 * HOUR));
    t.end(R, "t2", None);
    assert_eq!(t.mail.panes[R].busy_since, None);
}

#[test]
fn the_recipients_pane_closing_fails_it_and_tells_the_asker() {
    let mut t = T::new();
    t.send("q", A, R, None);
    t.handed("q", "r1");
    let out = t.go(Input::PaneClosed { pane: R.into() });
    assert_eq!(t.phase("q"), None);
    assert!(delivers(&out).iter().any(|(_, p, _)| p == A));
}

#[test]
fn a_busy_recipient_keeps_it_for_24_hours() {
    let mut t = T::new();
    t.send("q", A, R, None);
    t.handed("q", "r1");
    t.go(Input::Busy { pane: R.into(), since: Some(T0 - 16 * MINUTE) });
    t.at(23 * HOUR).go(Input::Tick);
    assert_eq!(t.phase("q"), Some(Phase::Handed));
    let s = t.mail.status("q").unwrap();
    assert!(s.contains("busy since 21:57"), "{s}");
    assert_eq!(t.mail.next_due(), Some(T0 + 24 * HOUR));
    let out = t.at(24 * HOUR).go(Input::Tick);
    assert_eq!(t.phase("q"), None);
    assert!(delivers(&out).iter().any(|(_, p, _)| p == A), "the asker hears");
}

#[test]
fn a_turn_missed_while_the_shell_was_away_is_read_back() {
    let mut t = T::new();
    t.send("q", A, R, None);
    t.handed("q", "r1");
    t.go(Input::Kick);
    let out = t.go(Input::ThreadRead { pane: R.into(), turn: "t1".into(), ids: vec!["q".into()], opened: vec![], ended: true, text: Some("late".into()), who: None });
    assert_eq!(t.answer_of("q"), Some(("gen-1".into(), How::Relay)));
    assert_eq!(accepted(&out), [("gen-1".to_string(), Kind::Answer)]);
}

#[test]
fn a_crash_after_an_attempt_hands_it_over_exactly_once() {
    for found in [false, true] {
        let mut t = T::new();
        t.send("q", A, R, None);
        assert!(t.mail.open["q"].attempt_open);
        // the process dies here: a new one replays the record
        let mut fresh = Mail::default();
        for e in &t.events {
            fresh.apply(e);
        }
        t.mail = fresh;
        let out = t.go(Input::Recover);
        assert!(matches!(&out.effects[..], [Effect::Lookup { id, .. }] if id == "q"));
        let out = t.go(Input::Lookup { id: "q".into(), found, session: Some("r1".into()) });
        if found {
            assert!(delivers(&out).is_empty());
        } else {
            assert_eq!(delivers(&out).len(), 1);
            t.handed("q", "r1");
        }
        let handed = t.events.iter().filter(|e| e.id == "q" && matches!(e.ev, Ev::Handed { .. })).count();
        assert_eq!(handed, 1, "found={found}");
    }
}

#[test]
fn failed_hand_overs_back_off_and_give_up_after_30_minutes() {
    let mut t = T::new();
    t.send("q", A, R, None);
    let mut at = 0;
    for want in [2, 4, 8] {
        t.go(Input::HandFailed { id: "q".into(), reason: "no session".into() });
        assert_eq!(t.mail.open["q"].retry_at, Some(T0 + at + want * SECOND));
        at += want * SECOND;
        let out = t.at(at).go(Input::Tick);
        assert_eq!(delivers(&out).len(), 1);
    }
    t.go(Input::HandFailed { id: "q".into(), reason: "no session".into() });
    let out = t.at(at + SECOND).go(Input::Kick);
    assert_eq!(delivers(&out).len(), 1, "a change in the panes tries at once");
    t.go(Input::HandFailed { id: "q".into(), reason: "no session".into() });
    let out = t.at(30 * MINUTE).go(Input::Tick);
    assert_eq!(t.phase("q"), None);
    assert!(out.events.iter().any(|e| e.id == "q" && matches!(e.ev, Ev::Failed { .. })));
}

#[test]
fn retries_stop_doubling_at_five_minutes() {
    assert_eq!(super::backoff::backoff(9), 5 * MINUTE);
    assert_eq!(super::backoff::backoff(40), 5 * MINUTE);
}

#[test]
fn a_refused_message_writes_nothing_and_says_why() {
    let mut t = T::new();
    let out = t.go(Input::Submit(Submit {
        id: "q".into(),
        from: A.into(),
        to: R.into(),
        body: "x".into(),
        in_reply_to: None,
        expect_reply: true,
        name: None,
        refuse: Some("rate".into()),
    }));
    assert!(out.events.is_empty() && out.bodies.is_empty());
    assert_eq!(out.answer, Some(Err("rate".into())));
    for i in 0..MAX_OPEN_PER_PANE {
        t.send(&format!("m{i}"), A, R, None);
    }
    let out = t.send("over", A, R, None);
    assert!(matches!(out.answer, Some(Err(ref e)) if e.contains("not yet dealt with")));
    assert!(out.events.is_empty());
}

#[test]
fn an_answer_owes_no_answer() {
    let mut t = T::started();
    t.end(R, "t1", Some("x"));
    t.handed("gen-1", "a1");
    t.turn(A, "u1", &["gen-1"]);
    assert_eq!(t.phase("q"), None, "read: closed");
    let out = t.end(A, "u1", Some("thanks"));
    assert!(accepted(&out).is_empty());
    assert!(t.mail.open.is_empty());
}

#[test]
fn an_outside_sender_is_owed_nothing() {
    let mut t = T::new();
    t.send("x", "external:cron", R, None);
    t.handed("x", "r1");
    t.turn(R, "t1", &["x"]);
    assert!(t.mail.open.is_empty(), "closed once taken up");
    let out = t.end(R, "t1", Some("done"));
    assert!(accepted(&out).is_empty());
}

#[test]
fn a_message_marked_as_expecting_no_reply_is_kept_so() {
    let mut t = T::new();
    t.go(Input::Submit(Submit {
        id: "n".into(),
        from: A.into(),
        to: R.into(),
        body: "fyi".into(),
        in_reply_to: None,
        expect_reply: false,
        name: None, refuse: None,
    }));
    assert!(!t.mail.open["n"].owes_reply());
    t.handed("n", "r1");
    t.turn(R, "t1", &["n"]);
    assert!(t.mail.open.is_empty());
}

#[test]
fn a_turn_whose_end_is_never_seen_fails_its_question_after_24_hours() {
    let mut t = T::started();
    assert_eq!(t.mail.next_due(), Some(T0 + 24 * HOUR), "a started question has a limit");
    t.at(24 * HOUR - 1).go(Input::Tick);
    assert_eq!(t.phase("q"), Some(Phase::Started));
    let out = t.at(24 * HOUR).go(Input::Tick);
    assert_eq!(t.phase("q"), None, "closed");
    assert!(out.events.iter().any(|e| e.id == "q" && matches!(e.ev, Ev::Failed { .. })));
    let shown: Vec<&str> = out
        .effects
        .iter()
        .filter_map(|e| match e {
            Effect::Show { pane, .. } => Some(pane.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(shown, [A, R], "a failure line on both panes, once each");
    assert!(delivers(&out).iter().any(|(_, p, _)| p == A), "the asker's session hears");
    assert!(delivers(&out).iter().any(|(_, p, _)| p == R), "the recipient's session hears");
}

/// The shell asks to be told when its turn's relayed answer arrived; a
/// hook does not.  The telling is a notice to the recipient's pane, sent
/// only once the answer reached the asker.
#[test]
fn a_recipient_that_asked_is_told_once_its_relayed_answer_arrived() {
    let who = |tell| Some(super::letter::Who { name: "worker#2002".into(), mode: None, tell });
    for tell in [true, false] {
        let mut t = T::started();
        t.go(Input::TurnEnded { pane: R.into(), turn: "t1".into(), text: Some("x".into()), who: who(tell) });
        assert!(t.mail.open["q"].tell == tell);
        let out = t.handed("gen-1", "a1");
        assert_eq!(t.phase("q"), Some(Phase::HandedBack));
        let told: Vec<_> = accepted(&out).into_iter().filter(|(_, k)| *k == Kind::Notice).collect();
        assert_eq!(told.len(), usize::from(tell), "tell={tell}");
        if tell {
            assert!(out.bodies.iter().any(|(_, b)| b.contains("was delivered to") && b.contains(A)), "{:?}", out.bodies);
            // it only tells: it waits for R's next turn
            assert!(delivers(&out).is_empty());
            let out = t.turn_mid(R, "t2", &[]);
            assert_eq!(delivers(&out).into_iter().map(|(id, p, _)| (id, p)).collect::<Vec<_>>(), [(told[0].0.clone(), R.to_string())]);
        }
    }
}

/// Codex may run one queued message in two turns; the first counts.
#[test]
fn a_message_taken_up_twice_counts_its_first_turn() {
    let mut t = T::started();
    t.turn(R, "t2", &["q"]);
    assert_eq!(t.mail.open["q"].turn.as_deref(), Some("t1"));
    let out = t.end(R, "t2", Some("from the second run"));
    assert!(accepted(&out).is_empty(), "the second run owes nothing");
    let out = t.end(R, "t1", Some("from the first"));
    assert_eq!(accepted(&out).len(), 1);
}

/// A pane address is named by its code until its name is known.
#[test]
fn a_pane_is_named_by_what_it_was_called_or_its_code() {
    let mut names = std::collections::HashMap::new();
    assert_eq!(super::machine::label(&names, "uds:/tmp/cc-socks/mp-abcdef-4751.sock"), "pane #4751");
    names.insert("uds:/tmp/cc-socks/mp-abcdef-4751.sock".to_string(), "asker#4751".to_string());
    assert_eq!(super::machine::label(&names, "uds:/tmp/cc-socks/mp-abcdef-4751.sock"), "asker#4751");
    assert_eq!(super::machine::label(&names, "external:x"), "external:x");
}

/// An attempt nobody ever finished (the process that opened it was
/// replaced, and no lookup answered for the pane) is not left open: it
/// fails when the time to hand it over is up, and the asker is told.
#[test]
fn an_attempt_nobody_finishes_fails_in_time_and_tells_the_asker() {
    let mut t = T::new();
    t.send("q", A, R, None);
    assert!(t.mail.open["q"].attempt_open, "the attempt is open");
    t.go(Input::Recover);
    let out = t.at(super::machine::HAND_LIMIT - SECOND).go(Input::Tick);
    assert_eq!(t.phase("q"), Some(Phase::Accepted), "still open just before the limit");
    assert!(delivers(&out).is_empty(), "not handed over twice while the attempt is open");
    let out = t.at(super::machine::HAND_LIMIT).go(Input::Tick);
    assert_eq!(t.phase("q"), None, "failed");
    assert!(delivers(&out).iter().any(|(_, p, _)| p == A), "the asker hears");
}

/// A message that fails is told to the pane it was for as well, once:
/// which sender's message, by its id, could not be delivered.
#[test]
fn a_failed_message_is_told_once_to_the_pane_it_was_for() {
    let mut t = T::new();
    t.send("q", A, R, None);
    let out = t.at(super::machine::HAND_LIMIT).go(Input::Tick);
    assert_eq!(t.phase("q"), None, "failed");
    let to_r: Vec<_> = delivers(&out).into_iter().filter(|(_, p, _)| p == R).collect();
    assert_eq!(to_r.len(), 1, "the recipient's pane hears, once: {to_r:?}");
    let text = &out.bodies.iter().find(|(id, _)| *id == to_r[0].0).expect("its text").1;
    assert!(text.contains("could not be delivered") && text.contains(super::event::short("q")), "{text}");
    let later = t.at(super::machine::HAND_LIMIT + MINUTE).go(Input::Tick);
    assert!(!delivers(&later).iter().any(|(id, p, _)| p == R && *id != to_r[0].0), "not again on a later tick");
}
