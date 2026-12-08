//! What an asking Claude session is told without asking: after a send,
//! where the message stands; with its session list, its open messages.
//! And a send to a pane whose address nobody listens on is put into
//! that pane's record by the hook, the model told not to send it again.

#![cfg(target_os = "macos")]

mod common;

use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::Duration;

use common::asker::*;
use common::{Fixture, eventually, next, send};
use marspot_peer::envelope::{self, Header, Mode};
use marspot_peer::frame::{self, Priority};
use marspot_peer::json::{self, Value};
use marspot_peer::panes;

/// The answerer's pane is not listened on (the message process is
/// past its cap there): the hook puts the message into that pane's
/// record and says so; the answerer gets it once, from the asker's
/// pane.  A record that has not answered within the hook's 100 ms, as on
/// a busy host, is said to be not confirmed yet, and that message
/// arrives too.  After the send the asker is told where it stands, and
/// its session list carries it too.
#[test]
fn an_unserved_pane_gets_the_message_through_its_record_and_the_asker_sees_where_it_stands() {
    let mut f = Fixture::new(10_000);
    let (a, _a_rx) = session(&mut f, "a1");
    let (b, b_rx) = session(&mut f, "b1");
    table(&f, &[("asker", 11, &a), ("answerer", 22, &b)]);
    f.ask(&format!(r#"{{"op":"panes","owner":"{OWNER}","open":[11]}}"#));
    assert!(std::os::unix::net::UnixStream::connect(panes::address_for(&f.dir, OWNER, 22)).is_err());

    let want_from = format!("uds:{}", panes::address_for(&f.dir, OWNER, 11).display());
    let mail = f.dir.join("mail");
    // the first hook finds the message process stopped until it answered,
    // past its 100 ms; the later ones, held a while too, wait as long as
    // it takes
    let long = Some(20_000);
    let send = |n: usize, hold: Option<u64>| {
        let body = format!("are you there {n}");
        let stopped = hold.is_none().then(|| common::Stopped::new(f.mail.id()));
        if hold.is_some() {
            common::stall(f.mail.id(), Duration::from_millis(300));
        }
        let out = hook_held(&f, &mail, &a, ("PreToolUse", "SendMessage", "c1"), send_input("answerer", &body), hold).0.unwrap();
        drop(stopped);
        assert_eq!(out.str_at("permissionDecision"), Some("deny"));
        let why = out.str_at("permissionDecisionReason").unwrap().to_string();
        let got = next(&b_rx);
        assert!(got.at(&["message", "content"]).and_then(Value::str).unwrap().contains(&body), "each once, in order");
        assert_eq!(got.str_at("from"), Some(want_from.as_str()), "from the asker's pane");
        let id = got.str_at("msg_id").unwrap().to_string();
        assert!(why.contains(&id[..8]), "{why}");
        (id, why)
    };
    let (_, why) = send(1, None);
    assert!(why.starts_with("Handed to marspot as message ") && why.contains("not yet confirmed"), "{why}");
    let (id, why) = send(2, long);
    assert!(why.starts_with("Delivered by marspot as message "), "{why}");
    assert!(why.contains("at most 256 panes") && why.ends_with("Do not send it again"), "{why}");
    let sent = 2;
    assert!(b_rx.recv_timeout(Duration::from_millis(500)).is_err(), "once");

    let post = |tool, call, input| hook_held(&f, &mail, &a, ("PostToolUse", tool, call), input, long).0.unwrap();
    let after = post("SendMessage", "c1", send_input("answerer", "are you there"));
    let said = after.str_at("additionalContext").unwrap();
    assert!(said.starts_with(&format!("marspot message {}: queued, handed to answerer#22 at ", &id[..8])), "{said}");
    assert!(said.contains("comes back to this pane (asker#11)"), "{said}");

    let list = post("ListAgents", "c2", json::obj([]));
    let text = list.str_at("additionalContext").unwrap();
    assert!(text.contains(&format!("Messages this pane sent that are still open ({sent}):")) && text.contains(&id[..8]), "{text}");
}

/// With the message process down the message waits in its outbox for
/// the next one; the model is told it waits, and it reaches the
/// answerer once the process is back.
#[test]
fn a_send_while_the_message_process_is_down_waits_for_it() {
    let mut f = Fixture::new(10_000);
    let (a, _a_rx) = session(&mut f, "a1");
    let (b, b_rx) = session(&mut f, "b1");
    table(&f, &[("asker", 11, &a), ("answerer", 22, &b)]);
    f.mail.kill().unwrap();
    f.mail.wait().unwrap();
    let out = hook(&f, &a, "PreToolUse", "SendMessage", "c1", send_input("answerer", "later then")).unwrap();
    let why = out.str_at("permissionDecisionReason").unwrap();
    assert!(why.starts_with("Handed to marspot as message ") && why.contains("restarting its message process") && !why.contains("Do not send it again"), "{why}");
    assert!(f.dir.join("mail/outbox.jsonl").exists());
    f.restart_mail();
    let got = next(&b_rx);
    assert!(got.at(&["message", "content"]).and_then(Value::str).unwrap().contains("later then"));
    assert!(b_rx.recv_timeout(Duration::from_millis(500)).is_err(), "once");
}

/// Right after a send whose message the record has not taken yet, the
/// asker is told nothing, never where an older question stands; a send
/// the hook never announced is not matched to any row either.
#[test]
fn an_older_question_is_never_reported_as_the_one_just_sent() {
    let mut f = Fixture::new(10_000);
    let (a, _a_rx) = session(&mut f, "a1");
    let (b, b_rx) = session(&mut f, "b1");
    table(&f, &[("asker", 11, &a), ("answerer", 22, &b)]);
    f.ask(&format!(r#"{{"op":"panes","owner":"{OWNER}","open":[11,22]}}"#));
    let from = format!("uds:{}", panes::address_for(&f.dir, OWNER, 11).display());
    let h = Header { from: from.clone(), from_name: Some("asker".into()), from_mode: Some(Mode::Bypass) };
    send(&panes::address_for(&f.dir, OWNER, 22), &frame::user_line(&envelope::encode(&h, "first?"), &from, Priority::Next, "q-old"));
    next(&b_rx);

    // the hook sends the next one on to the served address; Claude Code
    // would write it, and here it has not yet
    let out = hook(&f, &a, "PreToolUse", "SendMessage", "c2", send_input("answerer", "second?")).unwrap();
    assert!(out.get("updatedInput").is_some(), "{out:?}");
    assert_eq!(hook(&f, &a, "PostToolUse", "SendMessage", "c2", send_input("answerer", "second?")), None);
    assert_eq!(hook(&f, &a, "PostToolUse", "SendMessage", "c9", send_input("answerer", "second?")), None, "never announced");

    send(&panes::address_for(&f.dir, OWNER, 22), &frame::user_line(&envelope::encode(&h, "second?"), &from, Priority::Next, "q-new"));
    next(&b_rx);
    let after = hook(&f, &a, "PostToolUse", "SendMessage", "c2", send_input("answerer", "second?")).unwrap();
    let said = after.str_at("additionalContext").unwrap();
    assert!(said.starts_with("marspot message q-new"), "{said}");
}

/// A message process that takes connections and never answers: every
/// hook the asker runs is back within its bound, the PreToolUse
/// decision is made in the hook itself, and the message and the turn
/// report wait in the outbox afterwards.
#[test]
fn a_hung_message_process_holds_no_send_hook_past_its_bound() {
    let mut f = Fixture::new(10_000);
    let (a, _a_rx) = session(&mut f, "a1");
    let (b, _b_rx) = session(&mut f, "b1");
    table(&f, &[("asker", 11, &a), ("answerer", 22, &b)]);
    f.ask(&format!(r#"{{"op":"panes","owner":"{OWNER}","open":[11]}}"#));
    let hung = f.dir.join("hung");
    std::fs::create_dir_all(&hung).unwrap();
    let l = UnixListener::bind(hung.join("ctl.sock")).unwrap();
    std::thread::spawn(move || {
        let held: Vec<UnixStream> = l.incoming().flatten().collect();
        drop(held);
    });
    let bound = Duration::from_millis(400);
    let (out, took) = hook_at(&f, &hung, &a, "PreToolUse", "SendMessage", "c1", send_input("answerer", "anyone?"));
    assert!(took < bound, "PreToolUse took {took:?}");
    let why = out.unwrap().str_at("permissionDecisionReason").unwrap().to_string();
    assert!(why.starts_with("Handed to marspot as message ") && why.contains("not yet confirmed"), "{why}");
    for (event, tool) in [("PostToolUse", "SendMessage"), ("PostToolUse", "ListAgents")] {
        let (_, took) = hook_at(&f, &hung, &a, event, tool, "c1", send_input("answerer", "anyone?"));
        assert!(took < bound, "{event} {tool} took {took:?}");
    }
    let outbox = |n: usize| std::fs::read_to_string(hung.join("outbox.jsonl")).is_ok_and(|t| t.lines().count() == n);
    assert!(eventually(|| outbox(2)), "the turn report and the message wait for the process");
    let text = std::fs::read_to_string(hung.join("outbox.jsonl")).unwrap();
    assert!(text.contains(r#""op":"submit""#) && text.contains("anyone?"), "{text}");
}

/// A send whose sender's pane cannot be told (no readable table has the
/// asker, another one cannot be read) holds the hook no longer than its
/// own bound, not for the whole time the table is read again.
#[test]
fn a_sender_pane_unknown_holds_no_send_hook_past_its_bound() {
    let mut f = Fixture::new(10_000);
    let (a, _a_rx) = session(&mut f, "a1");
    let (b, b_rx) = session(&mut f, "b1");
    table(&f, &[("answerer", 22, &b)]);
    common::write_whole(&panes::path_for(&f.sessions, "/another-owner"), "");
    let (out, took) = hook_at(&f, &f.dir.join("mail"), &a, "PreToolUse", "SendMessage", "c1", send_input("answerer", "anyone?"));
    assert!(took < Duration::from_millis(400), "PreToolUse took {took:?}");
    let why = out.unwrap().str_at("permissionDecisionReason").unwrap().to_string();
    assert!(why.contains("cannot be told") && why.contains("nothing was sent"), "{why}");
    assert!(b_rx.recv_timeout(Duration::from_millis(500)).is_err(), "nothing reaches the answerer");
}

/// A stand-in message process in `dir`: each request line arrives on
/// the receiver; a submit is refused after `delay`, anything else is
/// answered `ok` at once.
fn refusing(dir: &Path, delay: Duration) -> std::sync::mpsc::Receiver<String> {
    use std::io::{BufRead, BufReader, Write};
    std::fs::create_dir_all(dir).unwrap();
    let l = UnixListener::bind(dir.join("ctl.sock")).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let mut line = String::new();
                let _ = BufReader::new(&c).read_line(&mut line);
                let answer: &[u8] = if line.contains(r#""op":"submit""#) {
                    std::thread::sleep(delay);
                    b"{\"ok\":false,\"error\":\"too many open messages (4096)\"}\n"
                } else {
                    b"{\"ok\":true,\"ids\":[]}\n"
                };
                let _ = (&c).write_all(answer);
                let _ = tx.send(line);
            });
        }
    });
    rx
}

fn refused_receipt(rx: &std::sync::mpsc::Receiver<String>, id: &str) -> Value {
    let r = next(rx);
    assert_eq!((r.str_at("action"), r.str_at("status"), r.str_at("status_detail")), (Some("peer_message_status"), Some("expired"), Some("refused")), "{r:?}");
    assert!(r.str_at("orig_msg_id").unwrap().starts_with(id), "{r:?}");
    r
}

/// The record refuses the message only after the hook has answered:
/// the model was told it is not confirmed, never that it was delivered,
/// and the refusal reaches the sending session with its reason.
#[test]
fn a_refusal_after_the_hook_answered_comes_back_to_the_sender() {
    let mut f = Fixture::new(10_000);
    let (a, a_rx) = session(&mut f, "a1");
    let (b, _b_rx) = session(&mut f, "b1");
    table(&f, &[("asker", 11, &a), ("answerer", 22, &b)]);
    let slow = f.dir.join("slow");
    let _seen = refusing(&slow, Duration::from_millis(300));
    let (out, took) = hook_at(&f, &slow, &a, "PreToolUse", "SendMessage", "c1", send_input("answerer", "too late?"));
    assert!(took < Duration::from_millis(400), "{took:?}");
    let why = out.unwrap().str_at("permissionDecisionReason").unwrap().to_string();
    assert!(why.starts_with("Handed to marspot as message ") && !why.contains("Do not send it again"), "{why}");
    let id = &why["Handed to marspot as message ".len()..][..8];
    let r = refused_receipt(&a_rx, id);
    let reason = r.str_at("reason").unwrap();
    assert!(reason.contains(&format!("message {id} was not delivered")) && reason.contains("too many open messages (4096)"), "{reason}");
}

/// A message left in the outbox that the next process refuses: its
/// sender is told, from the record of the pane it was meant for.  The
/// store's room is cut to a byte, so the record refuses the message
/// without hundreds of synced writes to fill it first.
#[test]
fn a_refusal_read_from_the_outbox_comes_back_to_the_sender() {
    let mut f = Fixture::with_env(10_000, &[("MARSPOT_TEST_MAIL_BODY_CAP_BYTES", "1")]);
    let (a, a_rx) = session(&mut f, "a1");
    let (b, _b_rx) = session(&mut f, "b1");
    table(&f, &[("asker", 11, &a), ("answerer", 22, &b)]);
    let to = format!("uds:{}", panes::address_for(&f.dir, OWNER, 22).display());
    f.mail.kill().unwrap();
    f.mail.wait().unwrap();
    let out = hook(&f, &a, "PreToolUse", "SendMessage", "c1", send_input("answerer", "no room")).unwrap();
    let why = out.str_at("permissionDecisionReason").unwrap().to_string();
    assert!(why.starts_with("Handed to marspot as message "), "{why}");
    let id = &why["Handed to marspot as message ".len()..][..8];
    f.restart_mail();
    let r = refused_receipt(&a_rx, id);
    assert!(r.str_at("reason").unwrap().contains("the message store is full"), "{r:?}");
    assert_eq!(r.str_at("from"), Some(to.as_str()));
}

/// Claude Code probes its matchers with an empty tool call id: the turn
/// is reported all the same, without announcing a send.
#[test]
fn an_empty_tool_call_id_does_not_sink_the_turn_report() {
    let mut f = Fixture::new(10_000);
    let (a, _a_rx) = session(&mut f, "a1");
    let (b, _b_rx) = session(&mut f, "b1");
    table(&f, &[("asker", 11, &a), ("answerer", 22, &b)]);
    let stand_in = f.dir.join("stand-in");
    let seen = refusing(&stand_in, Duration::ZERO);
    hook_at(&f, &stand_in, &a, "PreToolUse", "SendMessage", "", send_input("answerer", "probe"));
    let turn = std::iter::from_fn(|| seen.recv_timeout(Duration::from_secs(5)).ok()).find(|l| l.contains(r#""op":"turn""#)).expect("a turn report");
    assert!(!turn.contains("\"sending\""), "{turn}");
    assert!(marspot_peer::mail::control::parse(turn.trim_end()).is_ok(), "{turn}");
    let (after, _) = hook_at(&f, &stand_in, &a, "PostToolUse", "SendMessage", "", send_input("answerer", "probe"));
    assert!(after.is_none());
}
