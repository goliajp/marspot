//! A question that a Codex session's first turn takes up, in the world
//! of `codex_mail_tests`.

use marspot_peer::envelope::{self, Header, Mode};
use marspot_peer::frame::{self, Priority};
use marspot_peer::json::parse;

use super::codex_mail_tests::{CODEX, Claude, SID, T, content, pump, send, world};

fn question(from: &Claude, id: &str) -> String {
    let f = format!("uds:{}", from.socket.display());
    let h = Header { from: f.clone(), from_name: Some("asker".into()), from_mode: Some(Mode::Bypass) };
    frame::user_line(&envelope::encode(&h, "what is nine?"), &f, Priority::Next, id)
}

/// The thread can be followed only once its first turn ran, and codex
/// sends the end of that turn to nobody who follows it then: what the
/// turn took up is in what codex 0.171.0 answers to the first
/// `thread/read` after the thread went idle.
#[test]
fn a_question_the_first_turn_took_up_unheard_is_answered() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    w0.daemon.state.lock().unwrap().refused.push("thread/resume");
    let mut w = w0.worker();
    assert!(!w.bindings[&SID].subscribed);
    // as read from the codex configuration, which the daemon here has none of
    w.bindings.get_mut(&SID).unwrap().class = Mode::Bypass;
    w0.daemon.state.lock().unwrap().refused.clear();
    w0.panes(&mut w, &asker);
    send(&w0.addr(CODEX), &question(&asker, "q-9"));
    pump(&mut w, 1);

    assert_eq!(w0.phase("q-9").as_deref(), Some("handed"));

    let turns = parse(r#"[{"id":"t1","status":"completed","items":[{"type":"userMessage","clientId":"q-9"},{"type":"agentMessage","text":"nine","phase":null}]}]"#).unwrap();
    w0.daemon.state.lock().unwrap().read_turns.push((T.into(), turns));
    let idle = parse(&format!(r#"{{"method":"thread/status/changed","params":{{"threadId":"{T}","status":{{"type":"idle"}}}}}}"#)).unwrap();
    w.on_note(&w0.home, &idle);
    assert!(w.bindings[&SID].subscribed);
    // what the worker's loop does after each event
    w.read_unheard_ends();
    w.reconcile_codex();

    let a = asker.next(10).expect("the answer went back");
    assert!(content(&a).body.ends_with("nine"));
    assert!(asker.next(1).is_none(), "once");
}

/// A question written straight to the session's inbox, around the
/// record, taken up by the first turn: that turn ends before the thread
/// can be followed, so its end is never heard.  Once followed, the
/// thread is read back for what the shell owes outside the record, and
/// the turn's last text goes to the asker's pane once.
#[test]
fn a_question_around_the_record_the_first_turn_took_up_unheard_is_answered() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    w0.daemon.state.lock().unwrap().refused.push("thread/resume");
    let mut w = w0.worker();
    assert!(!w.bindings[&SID].subscribed);
    w.bindings.get_mut(&SID).unwrap().class = Mode::Bypass;
    w0.daemon.state.lock().unwrap().refused.clear();
    w0.panes(&mut w, &asker);
    let inbox = w.bindings[&SID].inbox.path.display().to_string();
    send(&inbox, &question(&asker, "q-out"));
    pump(&mut w, 1);
    assert_eq!(w0.phase("q-out"), None, "not in the record");

    // a SendMessage to somebody else answers nobody who asked
    let call = r#"{"type":"mcpToolCall","server":"marspot","tool":"SendMessage","status":"completed","arguments":{"to":"someone-else"}}"#;
    let turns = parse(&format!(
        r#"[{{"id":"t1","status":"completed","items":[{{"type":"userMessage","clientId":"q-out"}},{call},{{"type":"agentMessage","text":"nine","phase":null}}]}}]"#
    ))
    .unwrap();
    w0.daemon.state.lock().unwrap().read_turns.push((T.into(), turns));
    let idle = parse(&format!(r#"{{"method":"thread/status/changed","params":{{"threadId":"{T}","status":{{"type":"idle"}}}}}}"#)).unwrap();
    w.on_note(&w0.home, &idle);
    assert!(w.bindings[&SID].subscribed);
    w.read_unheard_ends();
    w.reconcile_codex();

    let a = asker.next(10).expect("the answer went back");
    let p = content(&a);
    assert_eq!(p.from_plugin.as_deref(), Some(marspot_peer::mail::letter::RELAY_PLUGIN));
    assert!(p.body.ends_with("nine"), "{}", p.body);
    let told = w0.daemon.state.lock().unwrap().inputs.last().cloned().unwrap();
    assert!(told.contains("was sent to asker#"), "{told}");
    w.bindings.get_mut(&SID).unwrap().reconciled = false;
    w.reconcile_codex();
    assert!(asker.next(1).is_none(), "once");
}
