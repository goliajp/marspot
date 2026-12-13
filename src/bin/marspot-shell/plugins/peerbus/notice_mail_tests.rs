//! Notices that once ended in a log line, against the real message
//! process: each either gets there or the record says it did not.

use std::path::PathBuf;

use marspot_peer::envelope::{self, Header, Mode};
use marspot_peer::frame::{self, IdleState, Priority};
use marspot_peer::json::{Value, parse};

use super::super::codex_mail_tests::{pump, send, wait, world, Claude, CODEX, SID};
use super::super::mail_proc;

/// Every event the record holds of kind `ev`.
fn events_of(ev: &str) -> Vec<Value> {
    let mut days: Vec<PathBuf> = std::fs::read_dir(mail_proc::dir()).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
    days.sort();
    days.iter()
        .flat_map(|d| std::fs::read_to_string(d).unwrap().lines().map(str::to_string).collect::<Vec<_>>())
        .filter_map(|l| parse(&l).ok())
        .filter(|v| v.str_at("ev") == Some(ev))
        .collect()
}

/// An idle notice for a subscriber goes through the message process:
/// one that arrives is written down as sent, one whose subscriber is
/// gone as not, with why.
#[test]
fn an_idle_notice_is_written_down_as_sent_or_not() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    let key = w.bindings[&SID].key;
    w.subscribe(key, format!("uds:{}", asker.socket.display()), "sub-1".into());
    w.subscribe(key, format!("uds:{}", w0.root.join("gone.sock").display()), "sub-2".into());
    w.fire(SID, IdleState::Idle);
    let n = asker.next(10).expect("the notice reached the subscriber");
    assert_eq!((n.str_at("action"), n.str_at("orig_msg_id")), (Some("peer_idle_notice"), Some("sub-1")));
    let notified = wait(|| Some(events_of("notified")).filter(|e| e.len() == 2)).expect("both outcomes are in the record");
    let of = |sub: &str| notified.iter().find(|v| v.str_at("id") == Some(sub)).cloned().unwrap();
    assert_eq!(of("sub-1").get("reason"), None, "sent");
    assert!(of("sub-2").str_at("reason").is_some(), "not sent, and why");
}

/// An idle notice for the Codex session that Codex does not take is
/// left to the record, which hands it over once Codex takes it.
#[test]
fn an_idle_notice_codex_refused_is_handed_over_later() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    let key = w.bindings[&SID].key;
    w0.daemon.state.lock().unwrap().refused.push("thread/queue/add");
    w.notice(key, &format!("uds:{}", asker.socket.display()), "idle", None);
    let open = w0.ask(r#"{"op":"open"}"#);
    let codex = format!("uds:{}", w0.addr(CODEX));
    let held = open.get("open").unwrap().arr().iter().any(|m| m.str_at("from") == Some("marspot") && m.str_at("to") == Some(codex.as_str()));
    assert!(held, "{}", open.to_json());
    w0.daemon.state.lock().unwrap().refused.clear();
    // the record tries again: what reaches the inbox is handed to Codex
    pump(&mut w, 1);
    let inputs = w0.daemon.state.lock().unwrap().inputs.clone();
    assert!(inputs.iter().any(|t| t.contains("Cross-session idle notice") || t.contains("idle")), "{inputs:?}");
}

/// A message the Codex session turns away (here: relayed through too
/// many sessions; a sender of another class is let in) fails in the
/// record at once, and its sender is told, in its own pane.
#[test]
fn a_message_turned_away_fails_and_its_sender_is_told() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    let f = format!("uds:{}", asker.socket.display());
    let chain = ["0123456789abcdef01234567"; 9].join(",");
    let content = format!("<{} from=\"{f}\" hop-chain=\"{chain}\" from-name=\"asker\" from-mode=\"prompting\">\ndo it\n</{}>", envelope::TAG, envelope::TAG);
    assert_eq!(envelope::parse(&content).and_then(|e| e.hop_chain).map(|h| h.len()), Some(9));
    send(&w0.addr(CODEX), &frame::user_line(&content, &f, Priority::Next, "q-class"));
    pump(&mut w, 1);
    assert!(wait(|| events_of("failed").iter().any(|v| v.str_at("id") == Some("q-class")).then_some(())).is_some());
    let mut told = false;
    for _ in 0..3 {
        let Some(v) = asker.next(10) else { break };
        let text = v.at(&["message", "content"]).and_then(Value::str).unwrap_or_default().to_string();
        if text.contains("turned it away") && text.contains("failed:") {
            told = true;
            break;
        }
    }
    assert!(told, "the sender heard why");
}

/// A sender that states the other permission class than the Codex
/// session runs in is handed over all the same, with the class it
/// stated, and the record says so.
#[test]
fn a_message_from_the_other_class_is_handed_to_codex() {
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    let other = match w.bindings[&SID].class {
        Mode::Bypass => Mode::Prompting,
        Mode::Prompting => Mode::Bypass,
    };
    let f = format!("uds:{}", asker.socket.display());
    let h = Header { from: f.clone(), from_name: Some("asker".into()), from_mode: Some(other) };
    send(&w0.addr(CODEX), &frame::user_line(&envelope::encode(&h, "check the other class"), &f, Priority::Next, "q-other"));
    pump(&mut w, 1);
    let inputs = w0.daemon.state.lock().unwrap().inputs.clone();
    let given = inputs.iter().find(|t| t.contains("check the other class")).unwrap_or_else(|| panic!("{inputs:?}"));
    assert!(given.contains(&format!(" from-mode=\"{}\"", other.as_str())), "the class the sender stated: {given}");
    assert_eq!(w0.daemon.state.lock().unwrap().client_ids, ["q-other"]);
    assert!(wait(|| events_of("handed").iter().any(|v| v.str_at("id") == Some("q-other")).then_some(())).is_some());
    assert!(events_of("failed").iter().all(|v| v.str_at("id") != Some("q-other")));
}

/// A message process from before idle notices went through it answers
/// `unknown op`: the shell sends the notice by the session's relay as
/// it did before, and the subscriber gets it all the same.
#[test]
fn an_older_message_process_leaves_the_notice_to_the_relay() {
    use std::io::{BufRead, BufReader, Write};
    let r = super::super::moving_tests::rig();
    let dir = mail_proc::dir();
    std::fs::create_dir_all(&dir).unwrap();
    let old = std::os::unix::net::UnixListener::bind(marspot_peer::mail::run::ctl_path(&dir)).unwrap();
    marspot_term::threads::spawn(move || {
        for c in old.incoming().flatten() {
            let mut line = String::new();
            let _ = BufReader::new(&c).read_line(&mut line);
            let _ = (&c).write_all(b"{\"ok\":false,\"error\":\"unknown op \\\"idle_notice\\\"\"}\n");
        }
    });
    let sub = r.root.join("subscriber.sock");
    let listener = std::os::unix::net::UnixListener::bind(&sub).unwrap();
    let to = format!("uds:{}", sub.display());
    let b = &r.w.bindings[&super::super::moving_tests::SID];
    let line = frame::idle_notice_line("sub-9", IdleState::Idle, 1, &format!("uds:{}", b.inbox.path.display()), "bypass", "n-1");
    super::idle_notice(&b.inbox.relay, &to, "sub-9", &line, "test");
    let (c, _) = listener.accept().unwrap();
    let _ = c.set_read_timeout(Some(std::time::Duration::from_secs(10)));
    let mut got = String::new();
    BufReader::new(c).read_line(&mut got).unwrap();
    assert_eq!(parse(&got).unwrap().str_at("orig_msg_id"), Some("sub-9"));
}

/// A full stash of messages drops nothing else: a subscription is
/// taken at once, an idle notice goes to the pane's record, and the
/// worker's end is kept past the cap.
#[test]
fn a_full_stash_keeps_notices_subscriptions_and_the_end() {
    use super::super::worker::{Event, MAX_STASH};
    use marspot_peer::frame::UserFrame;
    let w0 = world();
    let asker = Claude::start(&w0, "asker-1");
    let mut w = w0.worker();
    w0.panes(&mut w, &asker);
    let key = w.bindings[&SID].key;
    let from = format!("uds:{}", asker.socket.display());
    let h = Header { from: from.clone(), from_name: Some("asker".into()), from_mode: Some(Mode::Bypass) };
    for i in 0..MAX_STASH {
        let frame = UserFrame { expect_reply: true, content: envelope::encode(&h, "held"), from: Some(from.clone()), priority: Priority::Next, msg_id: Some(format!("held-{i}")) };
        w.stash.push_back(Event::Inbound { key, frame, peer_pid: None });
    }
    w.set_aside(Event::Subscribe { key, from: from.clone(), msg_id: "sub-1".into() });
    assert!(w.bindings[&SID].subs.iter().any(|(_, id)| id == "sub-1"), "taken at once");
    w.set_aside(Event::Notice { key, from: from.clone(), state: "idle".into(), finished_at: None });
    let codex = format!("uds:{}", w0.addr(CODEX));
    let open = w0.ask(r#"{"op":"open"}"#);
    let held = open.get("open").unwrap().arr().iter().any(|m| m.str_at("from") == Some("marspot") && m.str_at("to") == Some(codex.as_str()));
    assert!(held, "the record holds the notice: {}", open.to_json());
    assert_eq!(w.stash.len(), MAX_STASH);
    w.set_aside(Event::Stop);
    assert_eq!(w.stash.len(), MAX_STASH + 1);
    assert!(matches!(w.stash.back(), Some(Event::Stop)));
}
