//! A Codex recipient against the real message process (the world of
//! `codex_mail_tests`): a question that went around the record is still
//! answered, a hand-over whose report was lost is reported again, and a
//! thread's queue is read page by page.

use std::time::{Duration, Instant};

use marspot_peer::envelope::{self, Header, Mode};
use marspot_peer::frame::{self, Priority};
use marspot_peer::json::parse;
use marspot_peer::mail::letter::{self, RELAY_PLUGIN};

use crate::plugins::peerbus::codex_mail_tests::{ASKER, CODEX, Claude, SID, T, content, pump, send, wait, world};
use crate::plugins::peerbus::worker::Event;

fn question(from: &Claude, id: &str) -> String {
    let f = format!("uds:{}", from.socket.display());
    let h = Header { from: f.clone(), from_name: Some("asker".into()), from_mode: Some(Mode::Bypass) };
    frame::user_line(&envelope::encode(&h, "what is nine?"), &f, Priority::Next, id)
}

#[test]
fn a_direct_notice_neither_prompts_nor_owes_a_fallback_answer() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    let inbox = w.bindings[&SID].inbox.path.display().to_string();
    let notice = question(&asker, "notice").replace("what is nine?", r"marspot-expect-reply: no\ndone");
    send(&inbox, &notice);
    pump(&mut w, 1);
    let handed = w0.daemon.state.lock().unwrap().inputs.last().cloned().unwrap();
    assert!(!handed.contains("[marspot] Answer this"), "{handed}");
    let fallback = &mut w.bindings.get_mut(&SID).unwrap().turns.fallback;
    fallback.started("notice", "t");
    assert!(fallback.ended("t", |_, _| false).is_empty());
}

/// A sender from before pane addresses writes the question straight to
/// the Codex session's inbox.  The record never has it; the shell sees
/// that in the hand-over's answer, points Codex at the asker's pane, and
/// at the turn's end sends its answer there, once, and says so.
#[test]
fn a_question_written_straight_to_the_session_inbox_is_answered() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    let inbox = w.bindings[&SID].inbox.path.display().to_string();
    send(&inbox, &question(&asker, "q-out"));
    pump(&mut w, 1);
    let handed = w0.daemon.state.lock().unwrap().inputs.last().cloned().unwrap();
    assert!(handed.contains(&format!("to=\"asker#{ASKER}\"")), "{handed}");
    assert_eq!(w0.phase("q-out"), None, "not in the record");

    let note = |m: &str| parse(m).unwrap();
    let home = w0.home.clone();
    w.on_note(&home, &note(&format!(r#"{{"method":"turn/started","params":{{"threadId":"{T}","turn":{{"id":"t9"}}}}}}"#)));
    w.on_note(&home, &note(&format!(r#"{{"method":"item/completed","params":{{"threadId":"{T}","turnId":"t9","item":{{"type":"userMessage","id":"u","clientId":"q-out","content":[]}}}}}}"#)));
    w.on_note(&home, &note(&format!(r#"{{"method":"item/completed","params":{{"threadId":"{T}","turnId":"t9","item":{{"type":"agentMessage","id":"m","text":"nine","phase":"final_answer"}}}}}}"#)));
    w.on_note(&home, &note(&format!(r#"{{"method":"turn/completed","params":{{"threadId":"{T}","turn":{{"id":"t9","status":"completed"}}}}}}"#)));

    let a = asker.next(10).expect("the answer reached the asking pane");
    let p = content(&a);
    assert_eq!(p.from.as_deref(), Some(format!("uds:{}", w0.addr(CODEX)).as_str()));
    assert_eq!(p.from_plugin.as_deref(), Some(RELAY_PLUGIN));
    assert_eq!(letter::marks(&p.body), (None, false), "it asks for no answer");
    assert!(p.body.ends_with("nine"), "{}", p.body);
    assert!(asker.next(1).is_none(), "once");
    let told = w0.daemon.state.lock().unwrap().inputs.last().cloned().unwrap();
    assert!(told.contains("was sent to asker#4751"), "{told}");
}

/// The first report of a hand-over got lost: the message comes again,
/// is not handed to Codex twice, and its hand-over is reported again,
/// so it is not failed as never taken.
#[test]
fn a_message_that_comes_again_is_reported_handed_again() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    let at = |code: u16| format!("uds:{}", w0.addr(code));
    w0.ask(&format!(r#"{{"op":"submit","id":"q-again","from":"{}","to":"{}","body":{}}}"#, at(ASKER), at(CODEX), marspot_peer::json::Value::from(question(&asker, "q-again").trim_end()).to_json()));
    let until = Instant::now() + Duration::from_secs(10);
    let (key, frame, pid) = loop {
        assert!(Instant::now() < until, "the message never reached the codex inbox");
        if let Ok(Event::Inbound { key, frame, peer_pid }) = w.rx.recv_timeout(Duration::from_millis(200)) {
            break (key, frame, peer_pid);
        }
    };
    // as if handed once already, its report lost
    assert!(!w.bindings.get_mut(&SID).unwrap().seen.again(Some("q-again")));
    assert_eq!(w0.phase("q-again").as_deref(), Some("accepted"));
    w.deliver(key, frame, pid);
    assert!(wait(|| (w0.phase("q-again").as_deref() == Some("handed")).then_some(())).is_some());
    assert!(w0.daemon.state.lock().unwrap().client_ids.is_empty(), "not handed to Codex a second time");
}

/// Every page of a thread's queue is read; a page that cannot be read
/// gives no answer at all, never an empty queue.
#[test]
fn a_thread_queue_is_read_page_by_page() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    {
        let mut s = w0.daemon.state.lock().unwrap();
        s.page = Some(1);
        s.queue = ["c-1", "c-2", "c-3"].iter().map(|c| (T.to_string(), c.to_string())).collect();
    }
    let home = w0.home.clone();
    assert_eq!(w.queued_ids(&home, T), Ok(vec!["c-1".to_string(), "c-2".to_string(), "c-3".to_string()]));
    w0.daemon.state.lock().unwrap().refused.push("thread/queue/list");
    assert_eq!(w.queued_ids(&home, T), Err(crate::plugins::peerbus::codex_mail::QueueUnread::Failed));
    w0.daemon.state.lock().unwrap().unserved.push("thread/queue/list");
    assert_eq!(w.queued_ids(&home, T), Err(crate::plugins::peerbus::codex_mail::QueueUnread::NotServed), "an app-server from before the queue APIs");
}

/// A hand-over report the message process could not take at once waits
/// in its outbox; the record may well have the message, so the shell
/// does not carry the answer too.  The turn's answer reaches the asker
/// once, from the record.
#[test]
fn a_report_left_in_the_outbox_arms_no_second_answer() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    let dir = crate::plugins::peerbus::mail_proc::dir();
    let ctl = marspot_peer::mail::run::ctl_path(&dir);
    let aside = dir.join("ctl.sock.aside");
    send(&w0.addr(CODEX), &question(&asker, "q-left"));
    // nobody answers at the control socket while the hand-over is reported
    std::fs::rename(&ctl, &aside).unwrap();
    pump(&mut w, 1);
    std::fs::rename(&aside, &ctl).unwrap();
    assert!(dir.join("outbox.jsonl").exists(), "the report waits in the outbox");
    w0.ask(r#"{"op":"outbox"}"#);
    assert!(wait(|| (w0.phase("q-left").as_deref() == Some("handed")).then_some(())).is_some());

    let note = |m: &str| parse(m).unwrap();
    let home = w0.home.clone();
    w.on_note(&home, &note(&format!(r#"{{"method":"turn/started","params":{{"threadId":"{T}","turn":{{"id":"t8"}}}}}}"#)));
    w.on_note(&home, &note(&format!(r#"{{"method":"item/completed","params":{{"threadId":"{T}","turnId":"t8","item":{{"type":"userMessage","id":"u","clientId":"q-left","content":[]}}}}}}"#)));
    w.on_note(&home, &note(&format!(r#"{{"method":"item/completed","params":{{"threadId":"{T}","turnId":"t8","item":{{"type":"agentMessage","id":"m","text":"eight","phase":"final_answer"}}}}}}"#)));
    w.on_note(&home, &note(&format!(r#"{{"method":"turn/completed","params":{{"threadId":"{T}","turn":{{"id":"t8","status":"completed"}}}}}}"#)));
    let a = asker.next(10).expect("the record relays the answer");
    assert!(content(&a).body.ends_with("eight"));
    assert!(asker.next(2).is_none(), "once: the shell did not carry it as well");
}
