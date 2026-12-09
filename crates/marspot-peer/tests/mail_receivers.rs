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

use common::panes::*;
use common::{Fixture, eventually, next, send};
use marspot_peer::envelope::Mode;
use marspot_peer::json::Value;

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

/// How many turns of `session` the record in `mail` saw end.
fn turns_ended(mail: &Path, session: &str) -> Option<i64> {
    let v = marspot_peer::json::parse(&std::fs::read_to_string(mail.join("turns.state")).ok()?).ok()?;
    let row = v.get("panes")?.arr().iter().find(|p| p.str_at("session") == Some(session))?;
    row.get("n").and_then(Value::i64)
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
    common::write_whole(&f.sessions.join(format!("{}.json", s.pid)), &rec);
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

/// Gemini runs `AfterAgent` after a failed turn too: the mail takes the
/// end, and the turn is no end of one a person started.  A record that
/// cannot be read, or an older hook's report, keeps the mail going.
#[test]
fn a_failed_gemini_turn_ends_for_the_mail_and_not_for_the_person() {
    let mut f = Fixture::new(10_000);
    let (a, b) = (session(&mut f, "a"), session(&mut f, "b"));
    panes_are(&f, &[("asker", 11, "claude", &a), ("gem", 22, "gemini", &b)]);
    let spool = spooled(&f, &b, "gemini", "gs2");
    let mail = f.dir.join("mail");
    let env = [("MARSPOT_TEST_MAIL_DIR", mail.as_path())];
    let record = f.dir.join("session-gs2-record.jsonl");
    let (user, reply, error) = (r#"{"id":"u","type":"user","content":[{"text":"hi"}]}"#, r#"{"id":"g","type":"gemini","content":"a"}"#, r#"{"id":"e","type":"error","content":"[API Error: it failed]"}"#);
    let ended = || marspot_peer::mail::turns::ends(&mail).get("gs2").and_then(|e| e.ended_at);
    // the hook holds Gemini 100 ms at most and a child of its carries the
    // rest, so a turn's end is read once the record counted it: here with
    // the message process held past the hook's wait, as a busy host may
    let mut ends = 0;
    let mut after = |said: &str| {
        common::stall(f.mail.id(), std::time::Duration::from_millis(300));
        hook(&f, "gemini-hook", &format!(r#"{{"hook_event_name":"AfterAgent","session_id":"gs2","transcript_path":"{}","prompt_response":"{said}"}}"#, record.display()), &env);
        ends += 1;
        assert!(eventually(|| turns_ended(&mail, "gs2") == Some(ends)), "end {ends} counted");
    };

    send(&addr(&f, 22), &ask(&a, "asker", "q", "q-7"));
    keep_for_hook(&f, &b, &spool, "q-7");
    hook(&f, "gemini-hook", r#"{"hook_event_name":"BeforeAgent","session_id":"gs2"}"#, &env);
    std::fs::write(&record, format!("{user}\n{error}\n")).unwrap();
    after("as far as it got");
    assert!(body(&next(&a.rx)).body.ends_with("as far as it got"), "the asker hears of the failed turn");
    assert_eq!(ended(), None, "failed");
    std::fs::remove_file(&record).unwrap();
    after("x");
    assert!(events(&f, "q-7").contains(&"turn_ended".to_string()));
    assert_eq!(ended(), None, "no record to tell by");
    std::fs::write(&record, format!("{user}\n{error}\n{user}\n{reply}\n")).unwrap();
    after("x");
    let good = ended();
    assert!(good.is_some(), "the next turn went well");
    std::thread::sleep(std::time::Duration::from_millis(5));
    turn(&f, &addr(&f, 22), "gs2", "end", None, Some("x"));
    assert!(ended() > good, "an older hook does not say how its turn went");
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
    // the word that it arrived starts no turn: it goes with the next one
    assert_eq!(phase_of_notice(&f).as_deref(), Some("held"));
    f.ask(&format!(r#"{{"op":"report","input":"turn_started","pane":"{pane}","turn":"t2","ids":[]}}"#));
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

/// The phase of the one open notice from marspot.
fn phase_of_notice(f: &Fixture) -> Option<String> {
    let open = f.ask(r#"{"op":"open"}"#);
    open.get("open")?.arr().iter().find(|m| m.str_at("from") == Some("marspot")).and_then(|m| m.str_at("phase").map(str::to_string))
}
