//! What waits in an inbox the message process keeps reaches the shell
//! in order, over one connection, each frame answered; what is not
//! taken is passed on again by itself; what waits too long, finds no
//! room, or comes on a connection over the cap goes back to its sender;
//! and a relay whose message process is gone for good ends.

#![cfg(target_os = "macos")]

mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use common::{Fixture, eventually, listen, listen_acking, next, send};
use marspot_peer::frame::{self, Priority};
use marspot_peer::json::Value;

fn open(f: &Fixture, agent: marspot_proc::ProcId, upstream: &Path) -> Value {
    f.ask(&format!(
        r#"{{"op":"relay_open","agent_pid":{},"agent_start":{},"tag":"t","public_dir":"{}","upstream":"{}","acks":true}}"#,
        agent.pid,
        agent.start_us,
        f.dir.display(),
        upstream.display()
    ))
}

fn message(n: usize, from: &Path) -> String {
    frame::user_line(&format!("message {n}"), &format!("uds:{}", from.display()), Priority::Next, &format!("m-{n}"))
}

fn held(f: &Fixture) -> i64 {
    f.ask(r#"{"op":"relays"}"#).get("relays").unwrap().arr().first().and_then(|r| r.get("held")).and_then(Value::i64).unwrap()
}

fn public(v: &Value) -> PathBuf {
    PathBuf::from(v.str_at("public").unwrap())
}

fn ids(rx: &std::sync::mpsc::Receiver<String>, n: usize) -> Vec<String> {
    (0..n).map(|_| next(rx).str_at("msg_id").unwrap().to_string()).collect()
}

/// A full backlog: 256 frames wait while the shell has no image, one
/// more is refused, and all 256 reach the new image over one
/// connection, in order.  Taking the inbox back answers at once while
/// they are still being passed on.
#[test]
fn a_full_backlog_is_replayed_in_order_over_one_connection() {
    let mut f = Fixture::new(10_000);
    let agent = f.agent();
    let up = f.dir.join("up.sock");
    let opened = open(&f, agent, &up);
    let sender = f.dir.join("sender.sock");
    let replies = listen(&sender);
    for chunk in 0..4 {
        let lines: String = (chunk * 64..(chunk + 1) * 64).map(|n| message(n, &sender)).collect();
        send(&public(&opened), &lines);
        assert!(eventually(|| held(&f) == (chunk as i64 + 1) * 64), "{}", held(&f));
    }
    send(&public(&opened), &message(256, &sender));
    let r = next(&replies);
    assert_eq!((r.str_at("status_detail"), r.str_at("orig_msg_id")), (Some("refused"), Some("m-256")), "{r:?}");

    let (got, conns) = listen_acking(&up, None, Duration::from_millis(5));
    let t = Instant::now();
    open(&f, agent, &up);
    assert!(t.elapsed() < Duration::from_secs(1), "taking the inbox back waited {:?}", t.elapsed());
    let want: Vec<String> = (0..256).map(|n| format!("m-{n}")).collect();
    assert_eq!(ids(&got, 256), want, "none lost, in order");
    assert_eq!(conns.load(Ordering::SeqCst), 1, "over one connection");
    assert!(eventually(|| held(&f) == 0));
}

/// The shell does not take a frame (its queue is full), or listens only
/// later: the message process passes it on again by itself, in order,
/// with no new frame or open to prompt it.
#[test]
fn what_was_not_taken_is_passed_on_again_by_itself() {
    let mut f = Fixture::new(10_000);
    let agent = f.agent();
    let up = f.dir.join("up.sock");
    let opened = open(&f, agent, &up);
    let sender = f.dir.join("sender.sock");
    send(&public(&opened), &(0..3).map(|n| message(n, &sender)).collect::<String>());
    assert!(eventually(|| held(&f) == 3));
    // listening now, at the path already attached: nothing else happens
    let (got, conns) = listen_acking(&up, Some(1), Duration::ZERO);
    assert_eq!(ids(&got, 3), ["m-0", "m-1", "m-2"], "the one not taken comes again, in its place");
    assert_eq!(conns.load(Ordering::SeqCst), 2, "a second connection after `full`");
}

/// A frame the shell never takes is refused to its sender once it has
/// waited the limit, with nothing else happening meanwhile.
#[test]
fn a_frame_that_waits_too_long_is_refused() {
    let mut f = Fixture::with_env(10_000, &[("MARSPOT_TEST_MAIL_FORWARD_WAIT_MS", "800")]);
    let agent = f.agent();
    let opened = open(&f, agent, &f.dir.join("nobody.sock"));
    let sender = f.dir.join("sender.sock");
    let replies = listen(&sender);
    send(&public(&opened), &message(1, &sender));
    let r = next(&replies);
    assert_eq!((r.str_at("status_detail"), r.str_at("orig_msg_id")), (Some("refused"), Some("m-1")), "{r:?}");
    assert_eq!(held(&f), 0);
}

/// A connection over the cap gets a dropped receipt for each message,
/// not a silent close.
#[test]
fn a_connection_over_the_cap_gets_receipts() {
    let mut f = Fixture::new(10_000);
    let agent = f.agent();
    let opened = open(&f, agent, &f.dir.join("nobody.sock"));
    let inlet = f.dir.join("mail/relays").join(format!("{}-in.sock", opened.str_at("id").unwrap()));
    let idle: Vec<_> = (0..8).map(|_| std::os::unix::net::UnixStream::connect(&inlet).unwrap()).collect();
    std::thread::sleep(Duration::from_millis(200));
    let sender = f.dir.join("sender.sock");
    let replies = listen(&sender);
    send(&inlet, &message(5, &sender));
    let r = next(&replies);
    assert_eq!((r.str_at("status"), r.str_at("drop_reason"), r.str_at("orig_msg_id")), (Some("dropped"), Some("queue-full"), Some("m-5")), "{r:?}");
    drop(idle);
}

/// A relay whose message process was killed, and that no other claims,
/// ends after the wait; one claimed by the process that takes over
/// lives on past it.
#[test]
fn a_relay_ends_when_no_message_process_claims_it() {
    let env = [("MARSPOT_TEST_RELAY_ORPHAN_MS", "1500")];
    let mut f = Fixture::with_env(10_000, &env);
    let agent = f.agent();
    let relay = open(&f, agent, &f.dir.join("nobody.sock")).get("relay_pid").and_then(Value::i64).unwrap() as i32;
    f.mail.kill().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(marspot_peer::proc::alive(relay), "still within the wait");
    assert!(eventually(|| !marspot_peer::proc::alive(relay)), "nobody claimed it: it ends");

    let mut f = Fixture::with_env(10_000, &env);
    let agent = f.agent();
    let relay = open(&f, agent, &f.dir.join("nobody.sock")).get("relay_pid").and_then(Value::i64).unwrap() as i32;
    f.mail.kill().unwrap();
    f.restart_mail();
    std::thread::sleep(Duration::from_millis(2500));
    assert!(marspot_peer::proc::alive(relay), "claimed by the new message process");
    assert_eq!(f.ask(r#"{"op":"relays"}"#).get("relays").unwrap().arr().len(), 1);
}
