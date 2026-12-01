//! A question between panes, from the asking pane to its answer, with
//! real processes: the message process, sessions standing for agents
//! (a socket each, a registry record, a pane in the table), and the
//! reports their hooks make, through the control socket and through the
//! real `claude-hook`.

#![cfg(target_os = "macos")]

mod common;

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use common::{Fixture, eventually, listen, next, send};
use marspot_peer::envelope::{self, Header, Mode};
use marspot_peer::frame::{self, Priority};
use marspot_peer::json::Value;
use marspot_peer::panes;

const OWNER: &str = "/test-owner";

struct Session {
    pid: i32,
    socket: PathBuf,
    rx: Receiver<String>,
}

fn session(f: &mut Fixture, name: &str) -> Session {
    let pid = f.agent().pid;
    let socket = f.dir.join(format!("{name}.sock"));
    let rx = listen(&socket);
    f.record(pid, &socket);
    Session { pid, socket, rx }
}

/// The pane table: each pane `(base, code, agent, session)`; both open.
fn panes_are(f: &Fixture, rows: &[(&str, u16, &str, &Session)]) {
    let me = std::process::id() as i32;
    let row = |(base, code, agent, s): &(&str, u16, &str, &Session)| {
        let address = panes::address_for(&f.dir, OWNER, *code);
        format!(r#"{{"name":"{base}","pid":{},"socket":"{}","code":{code},"base":"{base}","agent":"{agent}","address":"{}"}}"#, s.pid, s.socket.display(), address.display())
    };
    let text = format!(r#"{{"owner":"{OWNER}","pid":{me},"procStart":"{}","panes":[{}]}}"#, marspot_peer::proc::lstart(me).unwrap(), rows.iter().map(row).collect::<Vec<_>>().join(","));
    std::fs::write(panes::path_for(&f.sessions, OWNER), text).unwrap();
    let codes: Vec<String> = rows.iter().map(|r| r.1.to_string()).collect();
    f.ask(&format!(r#"{{"op":"panes","owner":"{OWNER}","open":[{}]}}"#, codes.join(",")));
}

fn addr(f: &Fixture, code: u16) -> PathBuf {
    panes::address_for(&f.dir, OWNER, code)
}

fn ask(from: &Session, name: &str, body: &str, id: &str) -> String {
    let from = format!("uds:{}", from.socket.display());
    let h = Header { from: from.clone(), from_name: Some(name.into()), from_mode: Some(Mode::Bypass) };
    frame::user_line(&envelope::encode(&h, body), &from, Priority::Next, id)
}

/// A Claude transcript that took up messages `ids`.
fn transcript(f: &Fixture, name: &str, ids: &[&str]) -> PathBuf {
    let p = f.dir.join(format!("{name}.jsonl"));
    let lines: String = ids.iter().map(|id| format!(r#"{{"type":"attachment","attachment":{{"type":"queued_command","origin":{{"kind":"peer","msg_id":"{id}"}}}}}}"#) + "\n").collect();
    std::fs::write(&p, lines).unwrap();
    p
}

fn turn(f: &Fixture, pane: &Path, session: &str, event: &str, t: Option<&Path>, text: Option<&str>) -> Value {
    let mut req = format!(r#"{{"op":"turn","pane":"uds:{}","session":"{session}","event":"{event}","name":"pane","mode":"bypass""#, pane.display());
    if let Some(t) = t {
        req.push_str(&format!(r#","transcript":"{}""#, t.display()));
    }
    if let Some(text) = text {
        req.push_str(&format!(r#","text":"{text}""#));
    }
    req.push('}');
    f.ask(&req)
}

fn phase(f: &Fixture, id: &str) -> Option<String> {
    let open = f.ask(r#"{"op":"open"}"#);
    open.get("open").unwrap().arr().iter().find(|m| m.str_at("id") == Some(id)).and_then(|m| m.str_at("phase").map(str::to_string))
}

fn body(v: &Value) -> envelope::Parsed {
    envelope::parse(v.at(&["message", "content"]).and_then(Value::str).unwrap()).unwrap()
}

/// The events the record holds for `id`, in order.
fn events(f: &Fixture, id: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut days: Vec<PathBuf> = std::fs::read_dir(f.dir.join("mail")).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
    days.sort();
    for d in days {
        for l in std::fs::read_to_string(d).unwrap().lines() {
            let v = marspot_peer::json::parse(l).unwrap();
            if v.str_at("id") == Some(id) {
                out.push(v.str_at("ev").unwrap().to_string());
            }
        }
    }
    out
}

fn quiet(rx: &Receiver<String>) -> bool {
    rx.recv_timeout(Duration::from_millis(800)).is_err()
}

/// A Claude recipient's turn takes the question up and ends without
/// sending an answer: its last text goes back to the asking pane, once,
/// saying what it answers, and the asker's next turn reads it.
#[test]
fn a_claude_turn_that_sent_no_answer_has_its_last_text_relayed_once() {
    let mut f = Fixture::new(10_000);
    let (a, b) = (session(&mut f, "a"), session(&mut f, "b"));
    panes_are(&f, &[("asker", 11, "claude", &a), ("answerer", 22, "claude", &b)]);
    send(&addr(&f, 22), &ask(&a, "asker", "what is 2+2", "q-1"));
    assert_eq!(next(&b.rx).str_at("msg_id"), Some("q-1"));
    assert!(eventually(|| phase(&f, "q-1").as_deref() == Some("handed")));

    let tb = transcript(&f, "tb", &["q-1"]);
    let seen = turn(&f, &addr(&f, 22), "sb", "seen", Some(&tb), None);
    assert_eq!(seen.get("ids").unwrap().arr().len(), 1, "{seen:?}");
    turn(&f, &addr(&f, 22), "sb", "end", Some(&tb), Some("4"));
    let r = next(&a.rx);
    let p = body(&r);
    assert_eq!(p.from.as_deref(), Some(format!("uds:{}", addr(&f, 22).display()).as_str()));
    assert!(p.body.contains("marspot-in-reply-to: q-1") && p.body.ends_with("\n\n4"), "{}", p.body);
    assert!(quiet(&a.rx), "one answer");
    assert_eq!(phase(&f, "q-1").as_deref(), Some("handed_back"));

    let answer = r.str_at("msg_id").unwrap().to_string();
    let ta = transcript(&f, "ta", &[&answer]);
    turn(&f, &addr(&f, 11), "sa", "seen", Some(&ta), None);
    assert_eq!(phase(&f, "q-1"), None, "read: closed");
    assert_eq!(events(&f, "q-1"), ["accepted", "attempt", "handed", "started", "turn_ended", "answered", "handed_back", "read"]);
}

/// An answer the recipient sends to the asking pane in the turn that
/// took the question up is the answer: the turn's end relays nothing.
#[test]
fn an_answer_sent_in_the_turn_is_the_one_answer() {
    let mut f = Fixture::new(10_000);
    let (a, b) = (session(&mut f, "a"), session(&mut f, "b"));
    panes_are(&f, &[("asker", 11, "claude", &a), ("answerer", 22, "claude", &b)]);
    send(&addr(&f, 22), &ask(&a, "asker", "q", "q-2"));
    next(&b.rx);
    let tb = transcript(&f, "tb", &["q-2"]);
    turn(&f, &addr(&f, 22), "sb", "seen", Some(&tb), None);
    send(&addr(&f, 11), &ask(&b, "answerer", "here it is", "r-2"));
    assert_eq!(body(&next(&a.rx)).body, "here it is");
    turn(&f, &addr(&f, 22), "sb", "end", Some(&tb), Some("done, sent it"));
    assert!(quiet(&a.rx), "the turn's end sends nothing more");
    assert!(events(&f, "q-2").contains(&"answered".to_string()));
    assert!(!events(&f, "r-2").is_empty(), "the answer is in the record too");
}

/// The hook reports the turn's end while the message process is down
/// (killed outright): the report waits in its outbox, and the process
/// that starts next relays the answer, once.
#[test]
fn a_turn_that_ends_while_the_message_process_is_down_is_answered_when_it_is_back() {
    let mut f = Fixture::new(10_000);
    let (a, b) = (session(&mut f, "a"), session(&mut f, "b"));
    panes_are(&f, &[("asker", 11, "claude", &a), ("answerer", 22, "claude", &b)]);
    send(&addr(&f, 22), &ask(&a, "asker", "q", "q-3"));
    next(&b.rx);
    assert!(eventually(|| phase(&f, "q-3").as_deref() == Some("handed")));
    f.mail.kill().unwrap();
    let tb = transcript(&f, "tb", &["q-3"]);
    let stop = format!(
        r#"{{"hook_event_name":"Stop","session_id":"s{}","transcript_path":"{}","permission_mode":"bypassPermissions","last_assistant_message":"late answer"}}"#,
        b.pid,
        tb.display()
    );
    hook(&f, "claude-hook", &stop, &[]);
    assert!(f.dir.join("mail/outbox.jsonl").exists(), "left for the next process");
    f.restart_mail();
    let r = next(&a.rx);
    assert!(body(&r).body.ends_with("late answer"), "{:?}", body(&r).body);
    assert_eq!(body(&r).from_mode, Some(Mode::Bypass));
    assert!(quiet(&a.rx), "once");
    assert!(!f.dir.join("mail/outbox.jsonl").exists());
}

/// A real hook (`claude-hook`, `gemini-hook`, `kimi-hook`), as its
/// agent runs it: what it printed.
fn hook(f: &Fixture, which: &str, input: &str, env: &[(&str, &Path)]) -> String {
    let mut c = Command::new(env!("CARGO_BIN_EXE_marspot-peer"))
        .arg(which)
        .env("HOME", f.dir.join("home"))
        .envs(env.iter().map(|(k, v)| (*k, *v)))
        .env("MARSPOT_TEST_MAIL_DIR", f.dir.join("mail"))
        .env_remove("CLAUDE_CONFIG_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = c.wait_with_output().unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr)
}

/// A Gemini or Kimi session as marspot records it: its mail waits in
/// `spool` for the session's hook.
fn spooled(f: &Fixture, s: &Session, agent: &str, session: &str) -> PathBuf {
    let spool = f.dir.join(format!("{session}.jsonl"));
    let rec = format!(
        r#"{{"pid":{},"sessionId":"{session}","procStart":"{}","messagingSocketPath":"{}","entrypoint":"marspot-codex","marspotAgent":"{agent}","marspotSpool":"{}","marspotPermissionClass":"bypass"}}"#,
        s.pid,
        marspot_peer::proc::lstart(s.pid).unwrap(),
        s.socket.display(),
        spool.display()
    );
    std::fs::write(f.sessions.join(format!("{}.json", s.pid)), rec).unwrap();
    spool
}

/// What the shell does with a message for a Gemini or Kimi pane: keep
/// it in the session's spool under its id, and say it was handed.
fn keep_for_hook(f: &Fixture, b: &Session, spool: &Path, id: &str) {
    let line = next(&b.rx);
    assert_eq!(line.str_at("msg_id"), Some(id));
    let text = line.at(&["message", "content"]).and_then(Value::str).unwrap();
    assert!(marspot_peer::spool::append_with_id(spool, text, Some(id), 8).unwrap());
    f.ask(&format!(r#"{{"op":"report","input":"hand_ok","id":"{id}","session":"{}"}}"#, b.socket.display()));
}

/// Gemini: the hook that hands the session its mail says which messages
/// the turn took up; after the turn (`AfterAgent`) its answer goes back.
#[test]
fn a_gemini_turn_reports_what_it_took_and_its_answer() {
    let mut f = Fixture::new(10_000);
    let (a, b) = (session(&mut f, "a"), session(&mut f, "b"));
    panes_are(&f, &[("asker", 11, "claude", &a), ("gem", 22, "gemini", &b)]);
    let spool = spooled(&f, &b, "gemini", "gs1");
    send(&addr(&f, 22), &ask(&a, "asker", "q", "q-5"));
    keep_for_hook(&f, &b, &spool, "q-5");
    let mail = f.dir.join("mail");
    let env = [("MARSPOT_TEST_MAIL_DIR", mail.as_path())];
    let shown = hook(&f, "gemini-hook", r#"{"hook_event_name":"BeforeAgent","session_id":"gs1"}"#, &env);
    assert!(shown.contains("1 message from other agent sessions"), "{shown}");
    assert_eq!(phase(&f, "q-5").as_deref(), Some("started"));
    hook(&f, "gemini-hook", r#"{"hook_event_name":"AfterAgent","session_id":"gs1","prompt_response":"gemini says 4"}"#, &env);
    let r = next(&a.rx);
    assert!(body(&r).body.ends_with("gemini says 4") && body(&r).body.contains("q-5"), "{}", body(&r).body);
    assert!(quiet(&a.rx));
}

/// Kimi: its `Stop` says nothing of the answer, which is read from the
/// session's own record; a stop with mail waiting goes on instead.
#[test]
fn a_kimi_turn_answers_from_its_own_record() {
    let mut f = Fixture::new(10_000);
    let (a, b) = (session(&mut f, "a"), session(&mut f, "b"));
    panes_are(&f, &[("asker", 11, "claude", &a), ("kim", 22, "kimi", &b)]);
    let spool = spooled(&f, &b, "kimi", "session_k1");
    send(&addr(&f, 22), &ask(&a, "asker", "q", "q-6"));
    keep_for_hook(&f, &b, &spool, "q-6");
    let kimi = f.dir.join("kimi");
    let wire = kimi.join("sessions/wd_x/session_k1/agents/main");
    std::fs::create_dir_all(&wire).unwrap();
    std::fs::write(
        wire.join("wire.jsonl"),
        "{\"type\":\"turn.prompt\"}\n{\"type\":\"context.append_message\",\"message\":{\"role\":\"assistant\",\"content\":[{\"type\":\"text\",\"text\":\"kimi says 4\"}]}}\n",
    )
    .unwrap();
    let mail = f.dir.join("mail");
    let env = [("MARSPOT_TEST_MAIL_DIR", mail.as_path()), ("KIMI_CODE_HOME", kimi.as_path())];
    let stop = r#"{"hook_event_name":"Stop","session_id":"session_k1"}"#;
    let went_on = hook(&f, "kimi-hook", stop, &env);
    assert!(went_on.contains("1 message from other agent sessions"), "a stop with mail goes on: {went_on}");
    assert_eq!(phase(&f, "q-6").as_deref(), Some("started"));
    assert!(quiet(&a.rx), "the turn has not ended");
    hook(&f, "kimi-hook", stop, &env);
    let r = next(&a.rx);
    assert!(body(&r).body.ends_with("kimi says 4"), "{}", body(&r).body);
    assert!(quiet(&a.rx));
}

/// A Codex recipient: the shell reports the hand-over and the turn; the
/// answering session hears once its relayed answer reached the asker.
#[test]
fn a_codex_recipient_is_handed_and_told_by_the_shells_reports() {
    let mut f = Fixture::new(10_000);
    let (a, b) = (session(&mut f, "a"), session(&mut f, "b"));
    panes_are(&f, &[("asker", 11, "claude", &a), ("answerer", 22, "codex", &b)]);
    send(&addr(&f, 22), &ask(&a, "asker", "q", "q-4"));
    next(&b.rx);
    assert_eq!(phase(&f, "q-4").as_deref(), Some("accepted"), "written into the inbox is not handed");
    f.ask(r#"{"op":"report","input":"hand_ok","id":"q-4","session":"thread-1"}"#);
    let pane = format!("uds:{}", addr(&f, 22).display());
    f.ask(&format!(r#"{{"op":"report","input":"turn_started","pane":"{pane}","turn":"t1","ids":["q-4"]}}"#));
    f.ask(&format!(r#"{{"op":"report","input":"turn_ended","pane":"{pane}","turn":"t1","text":"from codex","name":"answerer#22","mode":"bypass","tell":true}}"#));
    let r = next(&a.rx);
    assert_eq!(body(&r).from_name.as_deref(), Some("answerer#22"));
    let told = next(&b.rx);
    let t = body(&told);
    assert_eq!(t.from_name.as_deref(), Some("marspot"));
    assert!(t.body.contains("was delivered to") && t.body.contains("asker"), "{}", t.body);
    assert!(quiet(&a.rx));
}

/// A message process that stopped while reading its outbox left the
/// rest in `outbox.taking`; the next one reads it before the outbox,
/// which a rename would otherwise have put over it.
#[test]
fn what_a_stopped_process_was_reading_from_its_outbox_is_read_again() {
    let mut f = Fixture::new(10_000);
    let (a, b) = (session(&mut f, "a"), session(&mut f, "b"));
    panes_are(&f, &[("asker", 11, "claude", &a), ("answerer", 22, "claude", &b)]);
    f.ask(r#"{"op":"stop"}"#);
    let submit = |id: &str| format!(r#"{{"op":"submit","id":"{id}","from":"uds:{}","to":"uds:{}","body":"x"}}"#, addr(&f, 11).display(), addr(&f, 22).display());
    std::fs::write(f.dir.join("mail/outbox.taking"), submit("left-1") + "\n").unwrap();
    std::fs::write(f.dir.join("mail/outbox.jsonl"), submit("left-2") + "\n").unwrap();
    f.restart_mail();
    assert!(phase(&f, "left-1").is_some(), "the half-read outbox");
    assert!(phase(&f, "left-2").is_some(), "the outbox after it");
    assert!(!f.dir.join("mail/outbox.taking").exists() && !f.dir.join("mail/outbox.jsonl").exists());
}
