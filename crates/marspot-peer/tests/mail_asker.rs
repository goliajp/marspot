//! What an asking Claude session is told without asking: after a send,
//! where the message stands; with its session list, its open messages.
//! And a send to a pane whose address nobody listens on is put into
//! that pane's record by the hook, the model told not to send it again.

#![cfg(target_os = "macos")]

mod common;

use std::path::PathBuf;

use common::{Fixture, listen, next};
use marspot_peer::json::{self, Value};
use marspot_peer::panes;

const OWNER: &str = "/test-owner";

struct Session {
    pid: i32,
    socket: PathBuf,
}

fn table(f: &Fixture, rows: &[(&str, u16, &Session)]) {
    let me = std::process::id() as i32;
    let row = |(base, code, s): &(&str, u16, &Session)| {
        let address = panes::address_for(&f.dir, OWNER, *code);
        format!(r#"{{"name":"{base}","pid":{},"socket":"{}","code":{code},"base":"{base}","agent":"claude","address":"{}"}}"#, s.pid, s.socket.display(), address.display())
    };
    let text = format!(r#"{{"owner":"{OWNER}","pid":{me},"procStart":"{}","panes":[{}]}}"#, marspot_peer::proc::lstart(me).unwrap(), rows.iter().map(row).collect::<Vec<_>>().join(","));
    std::fs::write(panes::path_for(&f.sessions, OWNER), text).unwrap();
}

fn session(f: &mut Fixture, name: &str) -> (Session, std::sync::mpsc::Receiver<String>) {
    let pid = f.agent().pid;
    let socket = f.dir.join(format!("{name}.sock"));
    let rx = listen(&socket);
    f.record(pid, &socket);
    (Session { pid, socket }, rx)
}

/// `marspot-peer claude-hook` run as Claude Code runs it, for session
/// `s`: its answer on stdout, parsed.
fn hook(f: &Fixture, s: &Session, event: &str, tool: &str, input: Value) -> Option<Value> {
    let req = json::obj([
        ("hook_event_name", event.into()),
        ("tool_name", tool.into()),
        ("session_id", format!("s{}", s.pid).into()),
        ("permission_mode", "bypassPermissions".into()),
        ("tool_input", input),
    ]);
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_marspot-peer"));
    cmd.arg("claude-hook").env("HOME", f.dir.join("home")).env("MARSPOT_TEST_MAIL_DIR", f.dir.join("mail")).env_remove("CLAUDE_CONFIG_DIR");
    for k in ["CODEX_THREAD_ID", "CLAUDECODE", "MARSPOT_STATE_DIR"] {
        cmd.env_remove(k);
    }
    cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    std::io::Write::write_all(child.stdin.as_mut().unwrap(), req.to_json().as_bytes()).unwrap();
    drop(child.stdin.take());
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    (!text.trim().is_empty()).then(|| json::parse(text.trim()).unwrap().get("hookSpecificOutput").cloned().unwrap())
}

fn send_input(to: &str, body: &str) -> Value {
    json::obj([("to", to.into()), ("message", body.into()), ("summary", "s".into())])
}

/// The answerer's pane is not listened on (the message process is
/// past its cap there): the hook puts the message into that pane's
/// record and says so; the answerer gets it once, from the asker's
/// pane.  After the send the asker is told where it stands, and its
/// session list carries it too.
#[test]
fn an_unserved_pane_gets_the_message_through_its_record_and_the_asker_sees_where_it_stands() {
    let mut f = Fixture::new(10_000);
    let (a, _a_rx) = session(&mut f, "a1");
    let (b, b_rx) = session(&mut f, "b1");
    table(&f, &[("asker", 11, &a), ("answerer", 22, &b)]);
    f.ask(&format!(r#"{{"op":"panes","owner":"{OWNER}","open":[11]}}"#));
    assert!(std::os::unix::net::UnixStream::connect(panes::address_for(&f.dir, OWNER, 22)).is_err());

    let out = hook(&f, &a, "PreToolUse", "SendMessage", send_input("answerer", "are you there")).unwrap();
    assert_eq!(out.str_at("permissionDecision"), Some("deny"));
    let why = out.str_at("permissionDecisionReason").unwrap();
    assert!(why.contains("at most 256 panes") && why.ends_with("Do not send it again"), "{why}");
    let got = next(&b_rx);
    assert!(got.at(&["message", "content"]).and_then(Value::str).unwrap().contains("are you there"));
    let want_from = format!("uds:{}", panes::address_for(&f.dir, OWNER, 11).display());
    assert_eq!(got.str_at("from"), Some(want_from.as_str()), "from the asker's pane");
    let id = got.str_at("msg_id").unwrap().to_string();
    assert!(why.contains(&id[..8]), "{why}");

    let after = hook(&f, &a, "PostToolUse", "SendMessage", send_input("answerer", "are you there")).unwrap();
    let said = after.str_at("additionalContext").unwrap();
    assert!(said.starts_with(&format!("marspot message {}: queued, handed to answerer#22 at ", &id[..8])), "{said}");
    assert!(said.contains("comes back to this pane (asker#11)"), "{said}");

    let list = hook(&f, &a, "PostToolUse", "ListAgents", json::obj([])).unwrap();
    let text = list.str_at("additionalContext").unwrap();
    assert!(text.contains("Messages this pane sent that are still open (1):") && text.contains(&id[..8]), "{text}");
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
    let out = hook(&f, &a, "PreToolUse", "SendMessage", send_input("answerer", "later then")).unwrap();
    let why = out.str_at("permissionDecisionReason").unwrap();
    assert!(why.contains("restarting its message process") && why.ends_with("Do not send it again"), "{why}");
    assert!(f.dir.join("mail/outbox.jsonl").exists());
    f.restart_mail();
    let got = next(&b_rx);
    assert!(got.at(&["message", "content"]).and_then(Value::str).unwrap().contains("later then"));
    assert!(b_rx.recv_timeout(std::time::Duration::from_millis(500)).is_err(), "once");
}
