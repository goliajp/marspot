//! The shell's own book of the questions outside the record.

use super::*;
use marspot_peer::frame;
use marspot_peer::json::parse;

fn owed(id: &str, turn: Option<&str>) -> Owed {
    Owed { id: id.into(), address: "/a/mp-abcdef-11.sock".into(), name: "asker#11".into(), turn: turn.map(str::to_string) }
}

fn call(to: &str, status: &str) -> Value {
    parse(&format!(r#"{{"type":"mcpToolCall","server":"marspot","tool":"SendMessage","status":"{status}","arguments":{{"to":"{to}"}}}}"#)).unwrap()
}

#[test]
fn a_turn_owes_what_it_took_up_unless_it_answered_the_pane() {
    let mut f = Fallback::default();
    f.owe(owed("q-1", None));
    f.owe(owed("q-2", None));
    f.started("q-1", "t1");
    let at = |to: &str, a: &str| to == "asker" && a == "/a/mp-abcdef-11.sock";
    assert!(f.ended("t0", at).is_empty(), "another turn");
    f.item("t1", &call("asker", "failed"));
    assert_eq!(f.ended("t1", at), vec![owed("q-1", Some("t1"))], "a refused call answered nobody");
    f.started("q-2", "t2");
    f.item("t2", &call("asker", "completed"));
    assert!(f.ended("t2", at).is_empty(), "the turn answered itself");
    f.owe(owed("q-3", Some("t3")));
    f.item("t3", &call("someone", "completed"));
    assert_eq!(f.ended("t3", at).len(), 1);
    for i in 0..40 {
        f.owe(owed(&format!("x{i}"), Some("t")));
        f.item("t", &call(&format!("x{i}"), "completed"));
        f.item("t", &call(&format!("x{i}"), "completed"));
    }
    assert_eq!((f.owed.len(), f.sent.len()), (OWED_MAX, SENT_MAX));
    assert_eq!(f.sent.iter().filter(|(_, to)| to == "x39").count(), 1, "a call read back again counts once");
}

#[test]
fn answers_held_for_an_address_are_capped_oldest_out() {
    let mut f = Fallback::default();
    let out: Vec<Option<Owed>> = (0..=OWED_MAX).map(|i| f.hold(owed(&format!("h{i}"), None), "x".into())).collect();
    assert!(out[..OWED_MAX].iter().all(Option::is_none));
    assert_eq!(out[OWED_MAX].as_ref().map(|o| o.id.as_str()), Some("h0"));
    assert_eq!(f.held.len(), OWED_MAX);
}

#[test]
fn the_answer_asks_for_none_and_is_marked_relayed() {
    let line = answer_line("uds:/a/mp-abcdef-22.sock", "worker#22", envelope::Mode::Bypass, &owed("q-123456789", None), "done");
    let Ok(frame::Inbound::User(f)) = frame::parse_line(line.trim_end()) else { panic!("{line}") };
    let p = envelope::parse(&f.content).unwrap();
    assert_eq!(p.from_plugin.as_deref(), Some(RELAY_PLUGIN));
    assert_eq!(marspot_peer::mail::letter::marks(&p.body), (None, false));
    assert!(p.body.contains("q-123456") && p.body.ends_with("done"), "{}", p.body);
    assert!(asker_pane(&f).is_none(), "a relayed answer owes nothing");
}
