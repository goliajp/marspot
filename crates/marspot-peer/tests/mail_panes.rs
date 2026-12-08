//! Pane addresses: the message process listens on each open pane's
//! address and hands what arrives to the session the pane runs then.
//! A message comes from its sender's pane, so the answer reaches that
//! pane after its session has restarted.

#![cfg(target_os = "macos")]

mod common;

use std::path::{Path, PathBuf};

use common::{Fixture, eventually, listen, next, send};
use marspot_peer::envelope::{self, Header, Mode};
use marspot_peer::frame::{self, Priority};
use marspot_peer::json::Value;
use marspot_peer::panes;

const OWNER: &str = "/test-owner";

struct Session {
    pid: i32,
    socket: PathBuf,
}

/// Write the pane table: each pane `(base, code, session)`.
fn table(f: &Fixture, rows: &[(&str, u16, Option<&Session>)]) {
    let me = std::process::id() as i32;
    let row = |(base, code, s): &(&str, u16, Option<&Session>)| {
        let address = panes::address_for(&f.dir, OWNER, *code);
        let (pid, socket) = s.map_or((me, String::new()), |s| (s.pid, format!(r#","socket":"{}""#, s.socket.display())));
        format!(r#"{{"name":"{base}","pid":{pid}{socket},"code":{code},"base":"{base}","agent":"claude","address":"{}"}}"#, address.display())
    };
    let (with, without): (Vec<_>, Vec<_>) = rows.iter().partition(|r| r.2.is_some());
    let text = format!(
        r#"{{"owner":"{OWNER}","pid":{me},"procStart":"{}","panes":[{}],"noInbox":[{}]}}"#,
        marspot_peer::proc::lstart(me).unwrap(),
        with.into_iter().map(row).collect::<Vec<_>>().join(","),
        without.into_iter().map(row).collect::<Vec<_>>().join(",")
    );
    common::write_whole(&panes::path_for(&f.sessions, OWNER), &text);
}

fn open_panes(f: &Fixture, codes: &[u16]) {
    let codes: Vec<String> = codes.iter().map(u16::to_string).collect();
    f.ask(&format!(r#"{{"op":"panes","owner":"{OWNER}","open":[{}]}}"#, codes.join(",")));
}

fn session(f: &mut Fixture, name: &str) -> (Session, std::sync::mpsc::Receiver<String>) {
    let pid = f.agent().pid;
    let socket = f.dir.join(format!("{name}.sock"));
    let rx = listen(&socket);
    f.record(pid, &socket);
    (Session { pid, socket }, rx)
}

fn message(from: &Path, name: &str, body: &str, id: &str) -> String {
    let from = format!("uds:{}", from.display());
    let h = Header { from: from.clone(), from_name: Some(name.into()), from_mode: Some(Mode::Bypass) };
    frame::user_line(&envelope::encode(&h, body), &from, Priority::Next, id)
}

fn sender_of(v: &Value) -> (String, String, String) {
    let p = envelope::parse(v.at(&["message", "content"]).and_then(Value::str).unwrap()).unwrap();
    (v.str_at("from").unwrap().to_string(), p.from.unwrap(), p.from_name.unwrap())
}

#[test]
fn an_answer_reaches_the_askers_pane_after_its_session_restarted() {
    let mut f = Fixture::new(10_000);
    let (a, _a_rx) = session(&mut f, "a1");
    let (b, b_rx) = session(&mut f, "b1");
    table(&f, &[("asker", 11, Some(&a)), ("answerer", 22, Some(&b))]);
    open_panes(&f, &[11, 22]);
    let (addr_a, addr_b) = (panes::address_for(&f.dir, OWNER, 11), panes::address_for(&f.dir, OWNER, 22));
    assert!(addr_a.exists() && addr_b.exists(), "both panes are listened for");

    // a asks b at b's pane address: b sees it come from a's pane
    send(&addr_b, &message(&a.socket, "asker", "a question", "q-1"));
    let q = next(&b_rx);
    let want = format!("uds:{}", addr_a.display());
    assert_eq!(sender_of(&q), (want.clone(), want.clone(), "asker#11".to_string()));
    assert_eq!(q.str_at("msg_id"), Some("q-1"), "the one id goes through");

    // a's session restarts; the pane stays open with no session for now
    f.end(a.pid);
    table(&f, &[("asker", 11, None), ("answerer", 22, Some(&b))]);
    open_panes(&f, &[11, 22]);
    send(&addr_a, &message(&b.socket, "answerer", "the answer", "r-1"));
    let (a2, a2_rx) = session(&mut f, "a2");
    assert!(a2_rx.try_recv().is_err());
    table(&f, &[("asker", 11, Some(&a2)), ("answerer", 22, Some(&b))]);
    open_panes(&f, &[11, 22]);
    let r = next(&a2_rx);
    let from_b = format!("uds:{}", addr_b.display());
    assert_eq!(sender_of(&r), (from_b.clone(), from_b, "answerer#22".to_string()));
    assert_eq!(r.str_at("msg_id"), Some("r-1"));

    // a pane that closes stops being listened for
    open_panes(&f, &[22]);
    assert!(eventually(|| !addr_a.exists()));
    assert!(addr_b.exists());
}

/// The sender's pane is decided when its message arrives.  A table that
/// cannot be read at that moment (here: empty, as a writer that
/// truncates in place leaves it for an instant) does not say the sender
/// is in no pane: it is read again, and once it reads the message comes
/// from the sender's pane, so its answer outlives the sender's session.
/// It is read again here for up to 30 s, so the table is restored in
/// time on a host however busy.
#[test]
fn the_senders_pane_is_read_when_its_message_arrives() {
    let mut f = Fixture::with_env(10_000, &[("MARSPOT_TEST_SENDER_UNKNOWN_MS", "30000")]);
    let (a, _a_rx) = session(&mut f, "a1");
    let (b, _b_rx) = session(&mut f, "b1");
    table(&f, &[("asker", 11, Some(&a)), ("answerer", 22, Some(&b))]);
    open_panes(&f, &[11, 22]);
    f.end(a.pid);
    table(&f, &[("asker", 11, None), ("answerer", 22, Some(&b))]);
    open_panes(&f, &[11, 22]);

    common::write_whole(&panes::path_for(&f.sessions, OWNER), "");
    send(&panes::address_for(&f.dir, OWNER, 11), &message(&b.socket, "answerer", "the answer", "r-2"));
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(!f.ask(r#"{"op":"open"}"#).to_json().contains("r-2"), "not taken while its sender's pane is unknown");
    table(&f, &[("asker", 11, None), ("answerer", 22, Some(&b))]);
    assert!(eventually(|| f.ask(r#"{"op":"open"}"#).to_json().contains("r-2")), "the record holds it");

    let (a2, a2_rx) = session(&mut f, "a2");
    table(&f, &[("asker", 11, Some(&a2)), ("answerer", 22, Some(&b))]);
    open_panes(&f, &[11, 22]);
    let pane_b = format!("uds:{}", panes::address_for(&f.dir, OWNER, 22).display());
    assert_eq!(sender_of(&next(&a2_rx)), (pane_b.clone(), pane_b, "answerer#22".to_string()));
}

/// A table that stays unreadable leaves the sender's pane unknown: the
/// message is turned down with a receipt that says why, not taken as
/// coming from a sender in no pane.
#[test]
fn a_message_is_turned_down_while_the_pane_table_cannot_be_read() {
    let mut f = Fixture::new(10_000);
    let (a, _a_rx) = session(&mut f, "a1");
    let (b, b_rx) = session(&mut f, "b1");
    table(&f, &[("asker", 11, Some(&a)), ("answerer", 22, Some(&b))]);
    open_panes(&f, &[11, 22]);

    common::write_whole(&panes::path_for(&f.sessions, OWNER), "");
    send(&panes::address_for(&f.dir, OWNER, 11), &message(&b.socket, "answerer", "the answer", "r-3"));
    let r = next(&b_rx);
    assert_eq!((r.str_at("status_detail"), r.str_at("orig_msg_id")), (Some("refused"), Some("r-3")), "{r:?}");
    assert!(r.to_json().contains("cannot be read"), "{r:?}");
    assert!(!f.ask(r#"{"op":"open"}"#).to_json().contains("r-3"), "the record does not hold it");
}

/// A table that cannot be read says nothing of a sender the readable
/// tables have: the message comes from its pane at once, not after the
/// unreadable one is read again and given up on.
#[test]
fn an_unreadable_table_of_another_marspot_does_not_hold_up_a_sender_in_a_readable_one() {
    let mut f = Fixture::new(10_000);
    let (a, a_rx) = session(&mut f, "a1");
    let (b, _b_rx) = session(&mut f, "b1");
    table(&f, &[("asker", 11, Some(&a)), ("answerer", 22, Some(&b))]);
    open_panes(&f, &[11, 22]);
    common::write_whole(&panes::path_for(&f.sessions, "/another-owner"), "");

    send(&panes::address_for(&f.dir, OWNER, 11), &message(&b.socket, "answerer", "the answer", "r-4"));
    let pane_b = format!("uds:{}", panes::address_for(&f.dir, OWNER, 22).display());
    assert_eq!(sender_of(&next(&a_rx)), (pane_b.clone(), pane_b, "answerer#22".to_string()));
}

/// A table unreadable and unchanged for over 30 s is left behind, not
/// being written: a sender no readable table has is taken to be in no
/// pane and keeps its own address, rather than turned down for good.
#[test]
fn a_table_unreadable_for_long_is_passed_over() {
    let mut f = Fixture::new(10_000);
    let (b, b_rx) = session(&mut f, "b1");
    table(&f, &[("answerer", 22, Some(&b))]);
    open_panes(&f, &[22]);
    let left = panes::path_for(&f.sessions, "/another-owner");
    common::write_whole(&left, "{\"owner\":");
    let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(120);
    std::fs::File::options().write(true).open(&left).unwrap().set_modified(long_ago).unwrap();

    let outside = f.dir.join("outside.sock");
    send(&panes::address_for(&f.dir, OWNER, 22), &message(&outside, "someone", "hi", "o-2"));
    let o = format!("uds:{}", outside.display());
    assert_eq!(sender_of(&next(&b_rx)), (o.clone(), o, "someone".to_string()));
}

/// A sender outside every pane keeps its own reply address.
#[test]
fn a_sender_in_no_pane_is_left_as_it_wrote() {
    let mut f = Fixture::new(10_000);
    let (b, b_rx) = session(&mut f, "b1");
    table(&f, &[("answerer", 22, Some(&b))]);
    open_panes(&f, &[22]);
    let outside = f.dir.join("outside.sock");
    send(&panes::address_for(&f.dir, OWNER, 22), &message(&outside, "someone", "hi", "o-1"));
    let o = format!("uds:{}", outside.display());
    assert_eq!(sender_of(&next(&b_rx)), (o.clone(), o, "someone".to_string()));
}

/// A connection to a pane address over the cap gets a dropped receipt
/// for each message, not a silent close.
#[test]
fn a_connection_over_the_cap_at_a_pane_gets_receipts() {
    let f = Fixture::new(10_000);
    table(&f, &[("p", 51, None)]);
    open_panes(&f, &[51]);
    let addr = panes::address_for(&f.dir, OWNER, 51);
    let idle: Vec<_> = (0..8).map(|_| std::os::unix::net::UnixStream::connect(&addr).unwrap()).collect();
    std::thread::sleep(std::time::Duration::from_millis(200));
    let sender = f.dir.join("sender.sock");
    let replies = listen(&sender);
    send(&addr, &message(&sender, "someone", "hi", "c-1"));
    let r = next(&replies);
    assert_eq!((r.str_at("status"), r.str_at("drop_reason"), r.str_at("orig_msg_id")), (Some("dropped"), Some("queue-full"), Some("c-1")), "{r:?}");
    drop(idle);
}

/// `marspot-peer send --from` as a person's script runs it, in this
/// fixture's home, the message process found through the test's dir.
fn send_cli(f: &Fixture, to: &str, body: &str) -> std::process::Output {
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_marspot-peer"));
    cmd.args(["send", "--from", "tester", to, body]).env("HOME", f.dir.join("home")).env("MARSPOT_TEST_MAIL_DIR", f.dir.join("mail")).env_remove("CLAUDE_CONFIG_DIR");
    for k in ["CODEX_THREAD_ID", "CLAUDECODE", "MARSPOT_STATE_DIR"] {
        cmd.env_remove(k);
    }
    cmd.stdin(std::process::Stdio::null()).output().unwrap()
}

/// A pane address nobody takes connections on is never gone around:
/// with the message process up but not listening there, the message
/// goes into the record through its control socket; with it down, into
/// the outbox the next one reads.  Either way it reaches the pane's
/// session, once, and never the session's own inbox directly.
#[test]
fn a_message_for_an_unserved_pane_address_waits_for_its_record() {
    let mut f = Fixture::new(10_000);
    let (b, b_rx) = session(&mut f, "b1");
    // in the table, and not listened for
    table(&f, &[("answerer", 22, Some(&b))]);
    assert!(std::os::unix::net::UnixStream::connect(panes::address_for(&f.dir, OWNER, 22)).is_err());

    let out = send_cli(&f, "answerer", "while it does not listen");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let got = next(&b_rx);
    assert!(got.at(&["message", "content"]).and_then(Value::str).unwrap().contains("while it does not listen"));
    let id = got.str_at("msg_id").unwrap().to_string();
    assert!(f.ask(r#"{"op":"open"}"#).to_json().contains(&id), "the record has it");

    // the message process is gone: the sender is told it waits
    f.mail.kill().unwrap();
    let out = send_cli(&f, &format!("uds:{}", b.socket.display()), "while it is down");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let said = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(said.contains("restarting its message process"), "{said}");
    assert!(f.dir.join("mail/outbox.jsonl").exists());
    assert!(b_rx.recv_timeout(std::time::Duration::from_millis(500)).is_err(), "not around the record");
    f.restart_mail();
    let late = next(&b_rx);
    assert!(late.at(&["message", "content"]).and_then(Value::str).unwrap().contains("while it is down"));
    assert!(b_rx.recv_timeout(std::time::Duration::from_millis(500)).is_err(), "once");
}

/// A receipt or another frame that is no message, sent to a pane's
/// address, reaches the session the pane runs now.
#[test]
fn a_receipt_at_a_pane_address_reaches_its_session() {
    let mut f = Fixture::new(10_000);
    let (b, b_rx) = session(&mut f, "b1");
    table(&f, &[("answerer", 22, Some(&b))]);
    open_panes(&f, &[22]);
    let receipt = frame::receipt_line(frame::Receipt::Refused, "uds:/tmp/cc-socks/x.sock", Some("q-1"), "class differs");
    send(&panes::address_for(&f.dir, OWNER, 22), &receipt);
    let got = next(&b_rx);
    assert_eq!((got.str_at("status_detail"), got.str_at("orig_msg_id")), (Some("refused"), Some("q-1")), "{got:?}");
}
