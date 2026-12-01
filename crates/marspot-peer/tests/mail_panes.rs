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
    std::fs::write(panes::path_for(&f.sessions, OWNER), text).unwrap();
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

/// A plain message of about `mb` megabytes from `from`.
fn big(from: &Path, mb: usize, id: &str) -> String {
    frame::user_line(&"x".repeat(mb << 20), &format!("uds:{}", from.display()), Priority::Next, id)
}

fn refused(rx: &std::sync::mpsc::Receiver<String>) -> (Option<String>, Option<String>) {
    let r = next(rx);
    (r.str_at("status_detail").map(str::to_string), r.str_at("orig_msg_id").map(str::to_string))
}

fn held(f: &Fixture) -> Vec<i64> {
    f.ask(r#"{"op":"relays"}"#).get("panes").unwrap().arr().iter().filter_map(|p| p.get("held").and_then(Value::i64)).collect()
}

/// A message for a pane with no session is refused once it has waited
/// the limit, with nothing else arriving or changing meanwhile.
#[test]
fn a_message_that_waits_too_long_for_a_pane_is_refused() {
    let f = Fixture::with_env(10_000, &[("MARSPOT_TEST_MAIL_POST_HOLD_MS", "800")]);
    table(&f, &[("empty", 33, None)]);
    open_panes(&f, &[33]);
    let sender = f.dir.join("sender.sock");
    let replies = listen(&sender);
    send(&panes::address_for(&f.dir, OWNER, 33), &message(&sender, "someone", "hello?", "w-1"));
    assert!(eventually(|| held(&f) == [1]));
    assert_eq!(refused(&replies), (Some("refused".into()), Some("w-1".into())));
    assert_eq!(held(&f), [0]);
}

/// What waits is bounded in bytes, per pane and for the whole process;
/// what does not fit is refused to its sender.
#[test]
fn what_waits_for_panes_is_bounded_in_bytes() {
    let f = Fixture::with_env(10_000, &[("MARSPOT_TEST_MAIL_BUDGET_BYTES", &(11usize << 20).to_string())]);
    table(&f, &[("a", 41, None), ("b", 42, None)]);
    open_panes(&f, &[41, 42]);
    let sender = f.dir.join("sender.sock");
    let replies = listen(&sender);
    let (a, b) = (panes::address_for(&f.dir, OWNER, 41), panes::address_for(&f.dir, OWNER, 42));
    send(&a, &big(&sender, 3, "a-1"));
    send(&a, &big(&sender, 3, "a-2"));
    assert!(eventually(|| held(&f) == [2, 0]));
    send(&a, &big(&sender, 3, "a-3"));
    assert_eq!(refused(&replies), (Some("refused".into()), Some("a-3".into())), "past the pane's 8 MB");
    send(&b, &big(&sender, 3, "b-1"));
    assert!(eventually(|| held(&f) == [2, 1]));
    send(&b, &big(&sender, 3, "b-2"));
    assert_eq!(refused(&replies), (Some("refused".into()), Some("b-2".into())), "past the process's 11 MB");
    assert_eq!(held(&f), [2, 1]);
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
