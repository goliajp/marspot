//! The inboxes the message process keeps: a relay hangs under it, what
//! arrives goes to the shell's socket, and a shell that replaces its
//! image finds the inbox at the same path with nothing lost.

#![cfg(target_os = "macos")]

mod common;

use std::path::Path;
use std::time::Duration;

use common::{Fixture, eventually, listen, next, send};
use marspot_peer::frame::{self, Priority};
use marspot_peer::json::Value;

fn open(f: &Fixture, agent: marspot_proc::ProcId, upstream: &Path) -> Value {
    f.ask(&format!(
        r#"{{"op":"relay_open","agent_pid":{},"agent_start":{},"tag":"thread-1","public_dir":"{}","upstream":"{}"}}"#,
        agent.pid,
        agent.start_us,
        f.dir.display(),
        upstream.display()
    ))
}

fn message(n: u32, from: &Path) -> String {
    frame::user_line(&format!("message {n}"), &format!("uds:{}", from.display()), Priority::Next, &format!("m-{n}"))
}

fn content(v: &Value) -> String {
    v.at(&["message", "content"]).and_then(Value::str).unwrap().to_string()
}

#[test]
fn an_inbox_keeps_its_path_and_its_messages_across_the_shells_exec() {
    let mut f = Fixture::new(10_000);
    let agent = f.agent();
    let up1 = f.dir.join("up1.sock");
    let first = listen(&up1);
    let opened = open(&f, agent, &up1);
    assert_eq!(opened.get("adopted").and_then(Value::bool), Some(false));
    let public = std::path::PathBuf::from(opened.str_at("public").unwrap());
    let relay_pid = opened.get("relay_pid").and_then(Value::i64).unwrap();
    let sender = f.dir.join("sender.sock");
    send(&public, &message(1, &sender));
    assert_eq!(content(&next(&first)), "message 1");

    // the image that listened is gone; what arrives now waits
    std::fs::remove_file(&up1).unwrap();
    f.shell_execs_and_says_hello();
    // one sender's connection keeps its order; separate connections
    // race each other through the relay, as they always have
    send(&public, &(message(2, &sender) + &message(3, &sender)));
    send(&public, &message(4, &sender));
    let held = || f.ask(r#"{"op":"relays"}"#).get("relays").unwrap().arr().first().and_then(|r| r.get("held")).and_then(Value::i64);
    assert!(eventually(|| held() == Some(3)), "three wait: {:?}", held());

    let up2 = f.dir.join("up2.sock");
    let second = listen(&up2);
    let again = open(&f, agent, &up2);
    assert_eq!(again.get("adopted").and_then(Value::bool), Some(true), "{again:?}");
    assert_eq!(again.str_at("public"), opened.str_at("public"), "the inbox path stays");
    assert_eq!(again.get("relay_pid").and_then(Value::i64), Some(relay_pid), "the same relay");
    let got: Vec<(String, String)> = (0..3).map(|_| next(&second)).map(|v| (content(&v), v.str_at("msg_id").unwrap().to_string())).collect();
    let mut ids: Vec<&str> = got.iter().map(|(_, id)| id.as_str()).collect();
    let at = |id: &str| ids.iter().position(|i| *i == id);
    assert!(at("m-2") < at("m-3"), "one connection's frames in order: {got:?}");
    ids.sort_unstable();
    assert_eq!(ids, ["m-2", "m-3", "m-4"], "none lost: {got:?}");
    assert!(got.iter().all(|(c, id)| c.strip_prefix("message ") == id.strip_prefix("m-")));
    assert!(first.try_recv().is_err(), "nothing went to the old image's socket");

    // the agent exits: so does its relay, and its inbox goes
    let pid = agent.pid;
    f.end(pid);
    assert!(eventually(|| !public.exists()), "the relay removed its inbox");
    assert!(eventually(|| f.ask(r#"{"op":"relays"}"#).get("relays").unwrap().arr().is_empty()));
}

/// A message waiting when its inbox closes is refused to its sender, by
/// id, through the session's relay: never dropped in silence.
#[test]
fn what_waits_when_an_inbox_closes_is_refused_to_its_sender() {
    let mut f = Fixture::new(10_000);
    let agent = f.agent();
    let opened = open(&f, agent, &f.dir.join("nobody.sock"));
    let public = std::path::PathBuf::from(opened.str_at("public").unwrap());
    let sender = f.dir.join("sender.sock");
    let replies = listen(&sender);
    send(&public, &message(7, &sender));
    let held = || f.ask(r#"{"op":"relays"}"#).get("relays").unwrap().arr()[0].get("held").and_then(Value::i64);
    assert!(eventually(|| held() == Some(1)));
    f.ask(&format!(r#"{{"op":"relay_close","id":"{}"}}"#, opened.str_at("id").unwrap()));
    let r = next(&replies);
    assert_eq!((r.str_at("action"), r.str_at("status_detail")), (Some("peer_message_status"), Some("refused")), "{r:?}");
    assert_eq!(r.str_at("orig_msg_id"), Some("m-7"));
    assert_eq!(r.str_at("from").map(str::to_string), Some(format!("uds:{}", public.display())));
    assert!(!public.exists(), "closed: its inbox is gone");
}

/// The shell quits: every relay goes with the message process.
#[test]
fn the_relays_end_with_the_message_process() {
    let mut f = Fixture::new(10_000);
    let agent = f.agent();
    let opened = open(&f, agent, &f.dir.join("nobody.sock"));
    let relay = opened.get("relay_pid").and_then(Value::i64).unwrap() as i32;
    f.ask(r#"{"op":"stop"}"#);
    assert!(f.mail.wait().unwrap().success());
    assert!(eventually(|| !marspot_peer::proc::alive(relay)), "the relay outlived the message process");
    assert!(!Path::new(opened.str_at("public").unwrap()).exists());
}

/// A message process that stops to hand over leaves the relays running,
/// and the one that takes over keeps them: same inbox, same relay.
#[test]
fn a_message_process_that_takes_over_keeps_the_relays() {
    let mut f = Fixture::new(10_000);
    let agent = f.agent();
    let up = f.dir.join("up.sock");
    let got = listen(&up);
    let opened = open(&f, agent, &up);
    let relay = opened.get("relay_pid").and_then(Value::i64).unwrap() as i32;
    f.ask(r#"{"op":"stop","keep":true}"#);
    assert!(f.mail.wait().unwrap().success());
    std::thread::sleep(Duration::from_millis(200));
    assert!(marspot_peer::proc::alive(relay), "handed over, the relay runs on");
    f.restart_mail();
    let listed = f.ask(r#"{"op":"relays"}"#);
    let rows = listed.get("relays").unwrap().arr();
    assert_eq!(rows.len(), 1, "{listed:?}");
    assert_eq!(rows[0].get("relay_pid").and_then(Value::i64), Some(i64::from(relay)));
    let public = std::path::PathBuf::from(opened.str_at("public").unwrap());
    send(&public, &message(9, &f.dir.join("sender.sock")));
    assert_eq!(content(&next(&got)), "message 9", "it still reaches the shell's socket");
    f.ask(r#"{"op":"stop"}"#);
    assert!(eventually(|| !marspot_peer::proc::alive(relay)), "a relay taken over ends with its new owner");
}
