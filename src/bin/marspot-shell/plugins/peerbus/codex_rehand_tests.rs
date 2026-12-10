//! A hand-over a Codex pane never got because an update cut it short:
//! looked up again by the new image, once, and only when the thread's
//! queue could be read.

use std::time::Duration;

use marspot_peer::json::Value;

use super::codex_mail::READ_TRIES;
use super::codex_mail_tests::{CODEX, Claude, SID, T, World, pump, question, send, wait, world};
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

/// The message process's record of one message.
fn open_row(w0: &World, id: &str) -> Option<Value> {
    let open = w0.ask(r#"{"op":"open"}"#);
    open.get("open").unwrap().arr().iter().find(|m| m.str_at("id") == Some(id)).cloned()
}

/// Questions whose hand-over the old image began, the old image then
/// gone, and a new worker bound: what the new image does next.
fn cut_short(w0: &World, asker: &Claude, ids: &[&str]) -> super::worker::Worker {
    let mut w = w0.worker();
    w0.panes(&mut w, asker);
    for id in ids {
        send(&w0.addr(CODEX), &question(asker, id));
    }
    for id in ids {
        let open = wait(|| open_row(w0, id).filter(|m| m.get("attempt_open").and_then(Value::bool) == Some(true)));
        assert!(open.is_some(), "the attempt on {id} was opened");
    }
    drop(w);
    // the new image is born after the attempt, as after a real update
    std::thread::sleep(Duration::from_millis(5));
    let mut w = w0.worker();
    w0.panes(&mut w, asker);
    w
}

fn asked(w0: &World, method: &str) -> usize {
    w0.daemon.state.lock().unwrap().asked.iter().filter(|m| *m == method).count()
}

/// A queue that cannot be read is read again a few times, once per
/// read-back however many hand-overs wait on it, and then left alone;
/// nothing is handed over, and the messages stay open for the message
/// process's limit to fail them (its own tests cover that).
#[test]
fn a_queue_that_cannot_be_read_is_read_five_times_however_many_messages_wait() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    w0.daemon.state.lock().unwrap().refused.push("thread/queue/list");
    let mut w = cut_short(&w0, &asker, &["q-61", "q-62"]);
    let before = asked(&w0, "thread/queue/list");
    let tries = READ_TRIES as usize;
    let mut asked_again = Vec::new();
    for _ in 0..tries {
        w.reconcile_codex();
        asked_again.push(w.bindings[&SID].recheck_at.is_some());
        w.bindings.get_mut(&SID).unwrap().recheck_at = Some(0);
    }
    assert_eq!(asked_again, [vec![true; tries - 1], vec![false]].concat(), "again after each failure but the last");
    assert_eq!(asked(&w0, "thread/queue/list") - before, tries, "one read per pass, not one per message");
    assert!(w0.daemon.state.lock().unwrap().client_ids.is_empty(), "nothing handed over on a queue it did not read");
    for id in ["q-61", "q-62"] {
        assert_eq!(open_row(&w0, id).and_then(|m| m.str_at("phase").map(str::to_string)).as_deref(), Some("accepted"), "{id} left open");
    }
}

/// An app-server from before the queue APIs: asked once, never again,
/// and not counted as a failed read.
#[test]
fn a_queue_the_app_server_does_not_serve_is_asked_once() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    w0.daemon.state.lock().unwrap().unserved.push("thread/queue/list");
    let mut w = cut_short(&w0, &asker, &["q-71"]);
    let before = asked(&w0, "thread/queue/list");
    w.reconcile_codex();
    assert_eq!(w.bindings[&SID].recheck_at, None, "nothing to look at again");
    assert!(w.bindings[&SID].queue_unserved);
    assert_eq!(w.bindings[&SID].queue_fails, 0, "not a failed read");
    w.bindings.get_mut(&SID).unwrap().recheck_at = Some(0);
    w.reconcile_codex();
    assert_eq!(asked(&w0, "thread/queue/list") - before, 1, "asked once");
    assert!(w0.daemon.state.lock().unwrap().client_ids.is_empty());
    // its app-server goes and comes back, perhaps a newer build: the
    // closed connection stops the binding hearing, and once it hears
    // again its queue is asked for once more
    w.bindings.get_mut(&SID).unwrap().stop_hearing();
    assert!(!w.bindings[&SID].queue_unserved, "the old answer is dropped");
    w.bindings.get_mut(&SID).unwrap().subscribed = true;
    w.reconcile_codex();
    assert_eq!(asked(&w0, "thread/queue/list") - before, 2, "asked again of the app-server that came back");
    assert!(w.bindings[&SID].queue_unserved, "which still does not serve it");
}

/// The old image did queue the message before it went: the new image
/// reads the queue before the thread, finds it there and does not queue
/// it again.
#[test]
fn a_message_the_old_image_queued_is_found_and_not_queued_again() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = cut_short(&w0, &asker, &["q-81"]);
    {
        let mut s = w0.daemon.state.lock().unwrap();
        s.queue.push((T.into(), "q-81".into()));
        s.asked.clear();
    }
    w.reconcile_codex();
    let again = w.rx.recv_timeout(Duration::from_secs(1));
    assert!(!matches!(again, Ok(Event::Inbound { .. })), "nothing reaches the inbox again");
    assert!(w0.daemon.state.lock().unwrap().client_ids.is_empty(), "not queued again");
    let s = w0.daemon.state.lock().unwrap().asked.clone();
    let pos = |m: &str| s.iter().position(|x| x == m);
    assert!(pos("thread/queue/list").is_some() && pos("thread/queue/list") < pos("thread/turns/list"), "the queue is read before the thread: {s:?}");
    assert!(wait(|| (w0.phase("q-81").as_deref() == Some("handed")).then_some(())).is_some(), "the hand-over the old image made is taken as made");
}

/// A thread that cannot be read is read again a few times, then left:
/// nothing is handed over, the message stays open for the message
/// process's limits, and the thread is read no more until it is followed
/// anew, which starts a fresh run of reads.
#[test]
fn a_thread_that_cannot_be_read_is_read_five_times_then_left_until_followed_anew() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    w0.daemon.state.lock().unwrap().refused.push("thread/turns/list");
    let mut w = cut_short(&w0, &asker, &["q-91"]);
    let before = asked(&w0, "thread/turns/list");
    let tries = READ_TRIES as usize;
    let mut asked_again = Vec::new();
    for _ in 0..tries {
        w.reconcile_codex();
        asked_again.push(w.bindings[&SID].recheck_at.is_some());
        w.bindings.get_mut(&SID).unwrap().recheck_at = Some(0);
    }
    assert_eq!(asked_again, [vec![true; tries - 1], vec![false]].concat(), "again after each failure but the last");
    assert_eq!(asked(&w0, "thread/turns/list") - before, tries, "one read per pass");
    w.bindings.get_mut(&SID).unwrap().recheck_at = None;
    w.reconcile_codex();
    assert_eq!(asked(&w0, "thread/turns/list") - before, tries, "not read again once given up");
    assert!(w0.daemon.state.lock().unwrap().client_ids.is_empty(), "nothing handed over on a thread it did not read");
    assert_eq!(open_row(&w0, "q-91").and_then(|m| m.str_at("phase").map(str::to_string)).as_deref(), Some("accepted"), "left open");

    w.bindings.get_mut(&SID).unwrap().stop_hearing();
    w.bindings.get_mut(&SID).unwrap().subscribed = true;
    w.reconcile_codex();
    assert_eq!(asked(&w0, "thread/turns/list") - before, tries + 1, "read again once followed anew");
    assert_eq!(w.bindings[&SID].read_fails, 1, "a fresh run of reads");
    assert!(w.bindings[&SID].recheck_at.is_some(), "and read again after it");
}

/// Handing a message over again after an update is the message process
/// passing on what its sender sent once, not the sender sending more: a
/// pane whose minute is already full of new messages takes it all the
/// same, and a new message is still turned away.
#[test]
fn a_message_handed_over_again_after_an_update_is_not_counted_against_the_rate() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = cut_short(&w0, &asker, &["q-95"]);
    let now = std::time::Instant::now();
    let rate = &mut w.bindings.get_mut(&SID).unwrap().rate;
    for i in 0..super::deliver::RATE_PER_MIN {
        assert!(rate.admit(now, Some(&format!("new-{i}"))), "new message {i} let in");
    }
    w.reconcile_codex();
    pump(&mut w, 1);
    assert_eq!(w0.daemon.state.lock().unwrap().client_ids, ["q-95"], "handed over again though the minute is full");
    assert!(wait(|| (w0.phase("q-95").as_deref() == Some("handed")).then_some(())).is_some(), "handed");

    send(&w0.addr(CODEX), &question(&asker, "q-96"));
    pump(&mut w, 1);
    assert_eq!(w0.daemon.state.lock().unwrap().client_ids, ["q-95"], "a new message is still turned away");
    assert!(wait(|| w0.phase("q-96").is_none().then_some(())).is_some(), "and fails");
}
