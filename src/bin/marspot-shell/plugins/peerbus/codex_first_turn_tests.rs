//! A question that a Codex session's first turn takes up, in the world
//! of `codex_mail_tests`.

use marspot_peer::envelope::{self, Header, Mode};
use marspot_peer::frame::{self, Priority};
use marspot_peer::json::parse;
use marspot_peer::mail::event::short;
use marspot_peer::panes::{self, Table};

use super::codex_mail::codex_fallback::Owed;

use super::codex_mail::READ_TRIES;
use super::codex_mail_tests::{ASKER, CODEX, Claude, SID, T, World, content, pump, send, world};
use super::worker::Worker;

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

/// A worker whose codex session was handed `id` straight to its inbox,
/// around the record, before its thread could be followed.
fn handed_around_the_record(w0: &World, asker: &Claude, id: &str) -> Worker {
    w0.daemon.state.lock().unwrap().refused.push("thread/resume");
    let mut w = w0.worker();
    assert!(!w.bindings[&SID].subscribed);
    w.bindings.get_mut(&SID).unwrap().class = Mode::Bypass;
    w0.daemon.state.lock().unwrap().refused.clear();
    w0.panes(&mut w, asker);
    let inbox = w.bindings[&SID].inbox.path.display().to_string();
    send(&inbox, &question(asker, id));
    pump(&mut w, 1);
    assert_eq!(w0.phase(id), None, "not in the record");
    w
}

/// The thread is followed, with `turns` (oldest first) what codex lists.
fn follow(w0: &World, w: &mut Worker, turns: &str) {
    w0.daemon.state.lock().unwrap().read_turns.push((T.into(), parse(turns).unwrap()));
    let idle = parse(&format!(r#"{{"method":"thread/status/changed","params":{{"threadId":"{T}","status":{{"type":"idle"}}}}}}"#)).unwrap();
    w.on_note(&w0.home, &idle);
    assert!(w.bindings[&SID].subscribed);
    w.read_unheard_ends();
}

fn note(w0: &World, w: &mut Worker, m: &str) {
    w.on_note(&w0.home, &parse(m).unwrap());
}

fn said(turn: &str, text: &str) -> String {
    format!(r#"{{"method":"item/completed","params":{{"threadId":"{T}","turnId":"{turn}","item":{{"type":"agentMessage","id":"m2","text":"{text}","phase":null}}}}}}"#)
}

fn ended(turn: &str) -> String {
    format!(r#"{{"method":"turn/completed","params":{{"threadId":"{T}","turn":{{"id":"{turn}","status":"completed"}}}}}}"#)
}

fn told(w0: &World) -> Vec<String> {
    w0.daemon.state.lock().unwrap().inputs.iter().filter(|i| i.contains("your turn's answer")).cloned().collect()
}

const TO_ASKER: &str = r#"{"type":"mcpToolCall","server":"marspot","tool":"SendMessage","status":"completed","arguments":{"to":"asker#4751"}}"#;

/// A turn still running when it is read back already sent the asker its
/// answer: what it says after that, heard live, is not sent a second time.
#[test]
fn a_running_turn_read_back_that_answered_the_asker_is_not_relayed() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = handed_around_the_record(&w0, &asker, "q-sent");
    follow(&w0, &mut w, &format!(r#"[{{"id":"t1","status":"inProgress","items":[{{"type":"userMessage","clientId":"q-sent"}},{TO_ASKER}]}}]"#));
    w.reconcile_codex();
    note(&w0, &mut w, &said("t1", "sent it"));
    note(&w0, &mut w, &ended("t1"));
    assert!(asker.next(2).is_none(), "the turn answered itself");
    assert!(told(&w0).is_empty(), "nothing to tell");
}

/// A turn still running when it is read back said its answer before:
/// at its end, heard live with nothing said since, that answer goes to
/// the asker.
#[test]
fn a_running_turn_read_back_relays_what_it_said_before() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = handed_around_the_record(&w0, &asker, "q-said");
    follow(&w0, &mut w, r#"[{"id":"t1","status":"inProgress","items":[{"type":"userMessage","clientId":"q-said"},{"type":"agentMessage","text":"nine","phase":null}]}]"#);
    w.reconcile_codex();
    assert!(asker.next(1).is_none(), "not before the turn ends");
    note(&w0, &mut w, &ended("t1"));
    let a = asker.next(10).expect("the answer went back");
    assert!(content(&a).body.ends_with("nine"));
    assert!(told(&w0).iter().any(|t| t.contains("was sent to asker#")), "{:?}", told(&w0));
}

/// A turn that took the question up and ended saying nothing: the
/// session is told its asker got no answer.
#[test]
fn a_turn_that_said_nothing_tells_the_session() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = handed_around_the_record(&w0, &asker, "q-mute");
    follow(&w0, &mut w, r#"[{"id":"t1","status":"inProgress","items":[{"type":"userMessage","clientId":"q-mute"}]}]"#);
    w.reconcile_codex();
    note(&w0, &mut w, &ended("t1"));
    assert!(asker.next(1).is_none());
    assert!(told(&w0).iter().any(|t| t.contains("was not delivered")), "{:?}", told(&w0));
}

/// A question no listed turn took up is looked for in the newest turns
/// only, not in the whole thread on every read-back.
#[test]
fn a_question_no_turn_took_up_reads_only_the_newest_turns() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = handed_around_the_record(&w0, &asker, "q-gone");
    let turns: Vec<String> = (0..40).map(|i| format!(r#"{{"id":"o{i}","status":"completed","items":[{{"type":"agentMessage","text":"x","phase":null}}]}}"#)).collect();
    w0.daemon.state.lock().unwrap().turns_paged = true;
    follow(&w0, &mut w, &format!("[{}]", turns.join(",")));
    let asked = |w0: &World| w0.daemon.state.lock().unwrap().asked.iter().filter(|m| *m == "thread/turns/list").count();
    let before = asked(&w0);
    w.reconcile_codex();
    let pages = asked(&w0) - before;
    assert_eq!(pages, 4, "the newest 16 turns are 4 pages of 4");
}

/// The thread could not be read back for what is owed outside the
/// record: it is read again later, a few times at most, and answers once
/// it can be read after it is followed anew.
#[test]
fn an_owed_read_back_that_failed_is_made_again() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = handed_around_the_record(&w0, &asker, "q-again");
    follow(&w0, &mut w, r#"[{"id":"t1","status":"completed","items":[{"type":"userMessage","clientId":"q-again"},{"type":"agentMessage","text":"nine","phase":null}]}]"#);
    w0.daemon.state.lock().unwrap().refused.push("thread/turns/list");
    let tries = READ_TRIES as usize;
    let mut again = Vec::new();
    for _ in 0..tries {
        w.reconcile_codex();
        again.push(w.bindings[&SID].recheck_at.is_some());
        w.bindings.get_mut(&SID).unwrap().recheck_at = Some(0);
    }
    assert_eq!(again, [vec![true; tries - 1], vec![false]].concat(), "again after each failure but the last");
    assert!(asker.next(1).is_none());

    w0.daemon.state.lock().unwrap().refused.clear();
    let b = w.bindings.get_mut(&SID).unwrap();
    b.stop_hearing();
    b.subscribed = true;
    b.recheck_at = None;
    w.reconcile_codex();
    let a = asker.next(10).expect("the answer went back");
    assert!(content(&a).body.ends_with("nine"));
}

/// A question steered into a turn heard to start, whose end came while
/// nobody followed the thread: followed again, the turn's answer goes to
/// the asker once.  A steered message has no client id in the listing.
#[test]
fn a_turn_heard_to_start_and_ended_unheard_is_answered_when_followed_again() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w.bindings.get_mut(&SID).unwrap().class = Mode::Bypass;
    w0.panes(&mut w, &asker);
    follow(&w0, &mut w, "[]");
    w.reconcile_codex();
    note(&w0, &mut w, &format!(r#"{{"method":"turn/started","params":{{"threadId":"{T}","turn":{{"id":"t1"}}}}}}"#));
    let f = format!("uds:{}", asker.socket.display());
    let h = Header { from: f.clone(), from_name: Some("asker".into()), from_mode: Some(Mode::Bypass) };
    let inbox = w.bindings[&SID].inbox.path.display().to_string();
    send(&inbox, &frame::user_line(&envelope::encode(&h, "what is nine?"), &f, Priority::Now, "q-steer"));
    pump(&mut w, 1);
    assert_eq!(w0.phase("q-steer"), None, "not in the record");
    w.bindings.get_mut(&SID).unwrap().stop_hearing();

    follow(&w0, &mut w, r#"[{"id":"t1","status":"completed","items":[{"type":"userMessage"},{"type":"agentMessage","text":"nine","phase":null}]}]"#);
    w.reconcile_codex();
    let a = asker.next(10).expect("the answer went back");
    assert!(content(&a).body.ends_with("nine"), "{}", content(&a).body);
    w.bindings.get_mut(&SID).unwrap().reconciled = false;
    w.reconcile_codex();
    note(&w0, &mut w, &ended("t1"));
    assert!(asker.next(1).is_none(), "once");
}

/// The answering pane had no address when its turn ended: the answer is
/// kept, not dropped, and goes to the asker once the pane has one.
#[test]
fn an_answer_from_a_pane_with_no_address_goes_once_it_has_one() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = handed_around_the_record(&w0, &asker, "q-later");
    follow(&w0, &mut w, r#"[{"id":"t1","status":"inProgress","items":[{"type":"userMessage","clientId":"q-later"},{"type":"agentMessage","text":"nine","phase":null}]}]"#);
    w.reconcile_codex();
    let address = w.pane_table.iter_mut().find(|p| p.sid == Some(SID)).unwrap().address.take();
    note(&w0, &mut w, &ended("t1"));
    assert!(asker.next(1).is_none());
    assert!(told(&w0).is_empty(), "nothing to tell yet: {:?}", told(&w0));
    w.reconcile_codex();
    assert!(asker.next(1).is_none(), "still no address");

    w.pane_table.iter_mut().find(|p| p.sid == Some(SID)).unwrap().address = address;
    assert!(w.bindings[&SID].recheck_at.is_some(), "the held answer has the thread looked at again");
    w.bindings.get_mut(&SID).unwrap().recheck_at = Some(0);
    w.reconcile_codex();
    let a = asker.next(10).expect("the answer went back");
    assert!(content(&a).body.ends_with("nine"));
    assert!(told(&w0).iter().any(|t| t.contains("was sent to asker#")), "{:?}", told(&w0));
    w.bindings.get_mut(&SID).unwrap().reconciled = false;
    w.reconcile_codex();
    assert!(asker.next(1).is_none(), "once");
}

/// marspot lets go of the session (an update's restart, a new thread or
/// process in the pane) with an answer held for an address and a
/// question still owed: the session is told of each, not left thinking
/// its asker will get them.
#[test]
fn letting_go_of_a_session_tells_it_of_held_answers_and_owed_questions() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = handed_around_the_record(&w0, &asker, "q-held");
    let inbox = w.bindings[&SID].inbox.path.display().to_string();
    send(&inbox, &question(&asker, "q-owed"));
    pump(&mut w, 1);
    follow(&w0, &mut w, r#"[{"id":"t1","status":"inProgress","items":[{"type":"userMessage","clientId":"q-held"},{"type":"agentMessage","text":"nine","phase":null}]}]"#);
    w.reconcile_codex();
    w.pane_table.iter_mut().find(|p| p.sid == Some(SID)).unwrap().address = None;
    note(&w0, &mut w, &ended("t1"));
    assert!(told(&w0).is_empty(), "{:?}", told(&w0));

    w.teardown();
    let t = told(&w0);
    assert_eq!(t.len(), 2, "{t:?}");
    assert!(t[0].contains(short("q-held")) && t[0].contains("before it had one"), "{t:?}");
    assert!(t[1].contains(short("q-owed")) && t[1].contains("before the turn that took the message up ended"), "{t:?}");
    assert!(t.iter().all(|t| t.contains("was not delivered")), "{t:?}");
    assert!(asker.next(1).is_none());
}

/// More answers wait for an address than are kept: the oldest is pushed
/// out, and the session is told it was not delivered.
#[test]
fn a_held_answer_pushed_out_by_newer_ones_is_told_to_the_session() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = handed_around_the_record(&w0, &asker, "q-0");
    follow(&w0, &mut w, r#"[{"id":"t1","status":"inProgress","items":[{"type":"userMessage","clientId":"q-0"},{"type":"agentMessage","text":"nine","phase":null}]}]"#);
    w.reconcile_codex();
    let address = asker.socket.display().to_string();
    let owe = |w: &mut Worker, id: &str, turn: &str| {
        let o = Owed { id: id.into(), address: address.clone(), name: "asker#4751".into(), turn: Some(turn.into()) };
        w.bindings.get_mut(&SID).unwrap().turns.fallback.owe(o);
    };
    for i in 1..16 {
        owe(&mut w, &format!("q-{i}"), "t1");
    }
    w.pane_table.iter_mut().find(|p| p.sid == Some(SID)).unwrap().address = None;
    note(&w0, &mut w, &ended("t1"));
    assert!(told(&w0).is_empty(), "sixteen are kept: {:?}", told(&w0));

    owe(&mut w, "q-16", "t2");
    note(&w0, &mut w, &said("t2", "ten"));
    note(&w0, &mut w, &ended("t2"));
    let t = told(&w0);
    assert_eq!(t.len(), 1, "{t:?}");
    assert!(t[0].contains(short("q-0")) && t[0].contains("was not delivered: this pane had no address to send it from for too long"), "{t:?}");
    assert!(asker.next(1).is_none());
}

/// The asker's pane closed before the turn that took its question up
/// ended: the turn's text the shell would relay reaches nobody, and the
/// answering session, which sent nothing, is told nothing of it, at the
/// turn's end nor when marspot lets go of a question still owed.
#[test]
fn an_asker_whose_pane_closed_is_answered_untold() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = handed_around_the_record(&w0, &asker, "q-mute");
    let inbox = w.bindings[&SID].inbox.path.display().to_string();
    send(&inbox, &question(&asker, "q-owed"));
    pump(&mut w, 1);
    follow(&w0, &mut w, r#"[{"id":"t1","status":"inProgress","items":[{"type":"userMessage","clientId":"q-mute"}]}]"#);
    w.reconcile_codex();
    close_asker(&mut w);
    note(&w0, &mut w, &ended("t1"));
    assert!(told(&w0).is_empty(), "{:?}", told(&w0));
    w.teardown();
    assert!(told(&w0).is_empty(), "{:?}", told(&w0));
}

/// The asker's pane closes: the pane table no longer lists it.
fn close_asker(w: &mut Worker) {
    w.pane_table.retain(|p| p.sid == Some(SID));
    let me = std::process::id() as i32;
    let table = Table { owner: w.owner.clone(), pid: me, proc_start: marspot_peer::proc::lstart(me).unwrap(), panes: w.pane_table.clone() };
    panes::write(&table).unwrap();
}

/// The asker's pane closed and its address went with it; the turn that
/// took its question up ends with text: the relay fails, and the
/// answering session is told nothing of it.
#[test]
fn a_relay_that_fails_for_an_asker_whose_pane_closed_is_untold() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = handed_around_the_record(&w0, &asker, "q-said");
    follow(&w0, &mut w, r#"[{"id":"t1","status":"inProgress","items":[{"type":"userMessage","clientId":"q-said"},{"type":"agentMessage","text":"nine","phase":null}]}]"#);
    w.reconcile_codex();
    close_asker(&mut w);
    std::fs::remove_file(w0.addr(ASKER)).unwrap();
    note(&w0, &mut w, &ended("t1"));
    assert!(asker.next(1).is_none(), "the address is gone");
    assert!(told(&w0).is_empty(), "{:?}", told(&w0));
}

/// More answers wait for an address than are kept, and the asker of the
/// one pushed out has closed: the answering session is told nothing.
#[test]
fn a_held_answer_pushed_out_for_an_asker_whose_pane_closed_is_untold() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = handed_around_the_record(&w0, &asker, "q-0");
    follow(&w0, &mut w, r#"[{"id":"t1","status":"inProgress","items":[{"type":"userMessage","clientId":"q-0"},{"type":"agentMessage","text":"nine","phase":null}]}]"#);
    w.reconcile_codex();
    let owe = |w: &mut Worker, id: &str, turn: &str| {
        let o = Owed { id: id.into(), address: w0.addr(ASKER), name: "asker#4751".into(), turn: Some(turn.into()) };
        w.bindings.get_mut(&SID).unwrap().turns.fallback.owe(o);
    };
    for i in 1..16 {
        owe(&mut w, &format!("q-{i}"), "t1");
    }
    close_asker(&mut w);
    w.pane_table.iter_mut().find(|p| p.sid == Some(SID)).unwrap().address = None;
    note(&w0, &mut w, &ended("t1"));
    owe(&mut w, "q-16", "t2");
    note(&w0, &mut w, &said("t2", "ten"));
    note(&w0, &mut w, &ended("t2"));
    assert!(told(&w0).is_empty(), "{:?}", told(&w0));
    assert!(asker.next(1).is_none());
}
