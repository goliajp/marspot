//! A hand-over a Codex pane never got because an update cut it short:
//! looked up again by the new image, once, and only when the thread's
//! queue could be read.

use std::time::Duration;

use marspot_peer::json::Value;

use super::codex_mail_tests::{CODEX, Claude, SID, pump, question, send, wait, world};
use super::worker::Event;

/// The update replaces the message process too: the old one opened the
/// attempt and was stopped before the shell handed the message over, the
/// new one starts from the same record, and the new image's worker binds
/// and reads back.  The message is handed over once, by the new image.
#[test]
fn a_message_whose_message_process_was_replaced_mid_hand_over_is_handed_over_once() {
    let mut w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    send(&w0.addr(CODEX), &question(&asker, "q-51"));
    let attempted = wait(|| {
        let open = w0.ask(r#"{"op":"open"}"#);
        open.get("open").unwrap().arr().iter().find(|m| m.str_at("id") == Some("q-51") && m.get("attempt_open").and_then(Value::bool) == Some(true)).cloned()
    });
    assert!(attempted.is_some(), "the attempt was opened");

    // the image goes before it read the frame, and the new image
    // replaces the message process before its worker binds
    drop(w);
    w0.replace_mail();
    let open = w0.ask(r#"{"op":"open"}"#);
    let q = open.get("open").unwrap().arr().iter().find(|m| m.str_at("id") == Some("q-51")).cloned();
    assert_eq!(q.as_ref().and_then(|m| m.get("attempt_open")).and_then(Value::bool), Some(true), "the new process still has it open: {q:?}");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    w.reconcile_codex();
    pump(&mut w, 1);
    assert_eq!(w0.daemon.state.lock().unwrap().client_ids, ["q-51"], "queued once, by the new image");
    assert!(wait(|| (w0.phase("q-51").as_deref() == Some("handed")).then_some(())).is_some(), "handed");
    w.reconcile_codex();
    let again = w.rx.recv_timeout(Duration::from_secs(1));
    assert!(!matches!(again, Ok(Event::Inbound { .. })), "nothing reaches the inbox again");
    assert_eq!(w0.daemon.state.lock().unwrap().client_ids, ["q-51"], "not queued again");
}

/// A hand-over cut short whose thread's queue cannot be read is looked
/// at again a few times and then left alone: the message process fails
/// it at its limit and tells both panes.  An app-server that does not
/// serve the queue at all is not asked again.
#[test]
fn a_queue_that_cannot_be_read_is_asked_a_few_times_and_one_not_served_once() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    send(&w0.addr(CODEX), &question(&asker, "q-61"));
    let attempted = wait(|| {
        let open = w0.ask(r#"{"op":"open"}"#);
        open.get("open").unwrap().arr().iter().find(|m| m.str_at("id") == Some("q-61") && m.get("attempt_open").and_then(Value::bool) == Some(true)).cloned()
    });
    assert!(attempted.is_some(), "the attempt was opened");
    drop(w);
    w0.daemon.state.lock().unwrap().refused.push("thread/queue/list");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    let mut asked_again = Vec::new();
    for _ in 0..super::codex_mail::READ_TRIES {
        w.reconcile_codex();
        asked_again.push(w.bindings[&SID].recheck_at.is_some());
        w.bindings.get_mut(&SID).unwrap().recheck_at = Some(0);
    }
    let tries = super::codex_mail::READ_TRIES as usize;
    assert_eq!(asked_again, [vec![true; tries - 1], vec![false]].concat(), "again after each failure but the last");
    assert_eq!(w.bindings[&SID].queue_fails, super::codex_mail::READ_TRIES);
    assert!(w0.daemon.state.lock().unwrap().client_ids.is_empty(), "nothing handed over on a queue it did not read");

    {
        let mut s = w0.daemon.state.lock().unwrap();
        s.refused.clear();
        s.unserved.push("thread/queue/list");
    }
    w.bindings.get_mut(&SID).unwrap().queue_fails = 0;
    w.reconcile_codex();
    assert_eq!(w.bindings[&SID].recheck_at, None, "a queue the app-server does not serve is not asked again");
    assert_eq!(w.bindings[&SID].queue_fails, 0, "and is not counted as a failed read");
    assert!(w0.daemon.state.lock().unwrap().client_ids.is_empty());
    assert_eq!(w0.phase("q-61").as_deref(), Some("accepted"), "left open, for the message process's limit");
}
