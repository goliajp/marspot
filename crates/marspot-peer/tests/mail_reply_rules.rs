//! Which message answers which, with real processes: two questions one
//! turn took up get one relay; a message to the asker answers all it
//! was asked so far; an acknowledgement owes no answer.

#![cfg(target_os = "macos")]

mod common;

use common::panes::*;
use common::{Fixture, eventually, next, send};
use marspot_peer::json::Value;

/// The record line of `ev` for message `id`.
fn record(f: &Fixture, id: &str, ev: &str) -> Option<Value> {
    let mut days: Vec<_> = std::fs::read_dir(f.dir.join("mail")).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
    days.sort();
    days.iter().flat_map(|d| std::fs::read_to_string(d).unwrap().lines().map(str::to_string).collect::<Vec<_>>()).filter_map(|l| marspot_peer::json::parse(&l).ok()).find(|v| v.str_at("id") == Some(id) && v.str_at("ev") == Some(ev))
}

/// Two questions from one pane, both in the answering session's inbox.
fn two_asked(f: &mut Fixture) -> (Session, Session) {
    let (a, b) = (session(f, "a"), session(f, "b"));
    panes_are(f, &[("asker", 11, "claude", &a), ("answerer", 22, "claude", &b)]);
    for id in ["q-early", "q-later"] {
        send(&addr(f, 22), &ask(&a, "asker", "a question", id));
        assert_eq!(next(&b.rx).str_at("msg_id"), Some(id));
    }
    assert!(eventually(|| phase(f, "q-later").as_deref() == Some("handed")));
    (a, b)
}

#[test]
fn two_questions_taken_up_in_one_turn_get_one_relay_naming_both() {
    let mut f = Fixture::new(10_000);
    let (a, _b) = two_asked(&mut f);
    let tb = transcript(&f, "tb", &["q-early", "q-later"]);
    turn(&f, &addr(&f, 22), "sb", "end", Some(&tb), Some("both handled"));
    let p = body(&next(&a.rx));
    assert!(p.body.contains("q-early, q-later") && p.body.ends_with("\n\nboth handled"), "{}", p.body);
    assert!(p.body.starts_with("(marspot: turn text, not an answer:"), "taken in mid-turn: {}", p.body);
    assert!(quiet(&a.rx), "one relay for both");
    assert_eq!((phase(&f, "q-early").as_deref(), phase(&f, "q-later").as_deref()), (Some("handed_back"), Some("handed_back")));
}

/// The field case, replayed: the answerer's turn, started by its own
/// person, takes both questions in and answers them in one message
/// naming the later one; its turn's text goes nowhere.  The asker's
/// thanks then reaches the answerer, owes nothing, and the answerer's
/// next turn text is not relayed for it.
#[test]
fn one_message_answers_both_and_the_thanks_for_it_owes_nothing() {
    let mut f = Fixture::new(10_000);
    let (a, b) = two_asked(&mut f);
    let tb = transcript(&f, "tb", &["q-early", "q-later"]);
    turn(&f, &addr(&f, 22), "sb", "seen", Some(&tb), None);
    send(&addr(&f, 11), &ask(&b, "answerer", "marspot-in-reply-to: q-later\nboth answered", "r-both"));
    assert!(body(&next(&a.rx)).body.contains("both answered"));
    turn(&f, &addr(&f, 22), "sb", "end", Some(&tb), Some("note for my own person"));
    assert!(quiet(&a.rx), "the turn's text is not relayed");
    for q in ["q-early", "q-later"] {
        let answered = record(&f, q, "answered").unwrap_or_else(|| panic!("{q} answered"));
        assert_eq!((answered.str_at("answer"), answered.str_at("how")), (Some("r-both"), Some("explicit")), "{q}");
    }

    let ta = transcript(&f, "ta", &["r-both"]);
    turn(&f, &addr(&f, 11), "sa", "seen", Some(&ta), None);
    assert_eq!((phase(&f, "q-early"), phase(&f, "q-later")), (None, None), "both read");
    send(&addr(&f, 22), &ask(&a, "asker", "thanks", "ack-1"));
    assert_eq!(next(&b.rx).str_at("msg_id"), Some("ack-1"), "the thanks is delivered");
    let accepted = record(&f, "ack-1", "accepted").expect("in the record");
    assert_eq!(accepted.get("expect_reply").and_then(Value::bool), Some(false), "{accepted:?}");
    let tb2 = transcript(&f, "tb2", &["ack-1"]);
    turn(&f, &addr(&f, 22), "sb", "end", Some(&tb2), Some("more for my own person"));
    assert!(quiet(&a.rx), "nothing is relayed for a thanks");
    assert!(record(&f, "ack-1", "answered").is_none());
}

/// A reporter without a transcript (Kimi) says which messages started
/// the turn: the relay for a turn its wake line started is no "turn
/// text", and the record marks the relay as marspot's.
#[test]
fn a_turn_the_reporter_saw_started_by_the_messages_relays_unlabelled() {
    let mut f = Fixture::new(10_000);
    let (a, _b) = two_asked(&mut f);
    let pane = addr(&f, 22);
    let seen = format!(r#"{{"op":"turn","pane":"uds:{}","session":"kb","event":"seen","ids":["q-early","q-later"],"opened":["q-early","q-later"],"name":"pane","mode":"bypass"}}"#, pane.display());
    assert_eq!(f.ask(&seen).get("ok").and_then(Value::bool), Some(true));
    turn(&f, &pane, "kb", "end", None, Some("both handled"));
    let relay = next(&a.rx);
    let p = body(&relay);
    assert!(p.body.starts_with("(Relayed by marspot:") && p.body.contains("q-early, q-later"), "{}", p.body);
    let id = relay.str_at("msg_id").unwrap().to_string();
    let accepted = record(&f, &id, "accepted").expect("in the record");
    assert_eq!(accepted.get("relay").and_then(Value::bool), Some(true), "{accepted:?}");
    let started = record(&f, "q-early", "started").expect("started");
    assert_eq!(started.get("opened").and_then(Value::bool), Some(true));
}
