//! A Claude session that asks other panes, with the real `claude-hook`:
//! its pane table, its session record and inbox, and the hook run as
//! Claude Code runs it.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use marspot_peer::json::{self, Value};
use marspot_peer::panes;

use super::{Fixture, listen};

pub const OWNER: &str = "/test-owner";

pub struct Session {
    pub pid: i32,
    pub socket: PathBuf,
}

pub fn table(f: &Fixture, rows: &[(&str, u16, &Session)]) {
    let me = std::process::id() as i32;
    let row = |(base, code, s): &(&str, u16, &Session)| {
        let address = panes::address_for(&f.dir, OWNER, *code);
        format!(r#"{{"name":"{base}","pid":{},"socket":"{}","code":{code},"base":"{base}","agent":"claude","address":"{}"}}"#, s.pid, s.socket.display(), address.display())
    };
    let text = format!(r#"{{"owner":"{OWNER}","pid":{me},"procStart":"{}","panes":[{}]}}"#, marspot_peer::proc::lstart(me).unwrap(), rows.iter().map(row).collect::<Vec<_>>().join(","));
    super::write_whole(&panes::path_for(&f.sessions, OWNER), &text);
}

pub fn session(f: &mut Fixture, name: &str) -> (Session, Receiver<String>) {
    let pid = f.agent().pid;
    let socket = f.dir.join(format!("{name}.sock"));
    let rx = listen(&socket);
    f.record(pid, &socket);
    (Session { pid, socket }, rx)
}

/// `marspot-peer claude-hook` run as Claude Code runs it, for session
/// `s` in tool call `call`: its answer on stdout, parsed.
pub fn hook(f: &Fixture, s: &Session, event: &str, tool: &str, call: &str, input: Value) -> Option<Value> {
    hook_at(f, &f.dir.join("mail"), s, event, tool, call, input).0
}

/// [`hook`] with `mail` as the message process's directory; also how
/// long it held the session (until its stdout closed).
pub fn hook_at(f: &Fixture, mail: &Path, s: &Session, event: &str, tool: &str, call: &str, input: Value) -> (Option<Value>, Duration) {
    hook_held(f, mail, s, (event, tool, call), input, None)
}

/// [`hook_at`], waiting up to `hold` ms for the message process instead
/// of the hook's own 100 ms.
pub fn hook_held(f: &Fixture, mail: &Path, s: &Session, (event, tool, call): (&str, &str, &str), input: Value, hold: Option<u64>) -> (Option<Value>, Duration) {
    let start = Instant::now();
    let req = json::obj([
        ("hook_event_name", event.into()),
        ("tool_name", tool.into()),
        ("tool_use_id", call.into()),
        ("session_id", format!("s{}", s.pid).into()),
        ("permission_mode", "bypassPermissions".into()),
        ("tool_input", input),
    ]);
    let mut cmd = std::process::Command::new(env!("CARGO_BIN_EXE_marspot-peer"));
    cmd.arg("claude-hook").env("HOME", f.dir.join("home")).env("MARSPOT_TEST_MAIL_DIR", mail).env_remove("CLAUDE_CONFIG_DIR");
    for k in ["CODEX_THREAD_ID", "CLAUDECODE", "MARSPOT_STATE_DIR", "MARSPOT_TEST_HOOK_HOLD_MS"] {
        cmd.env_remove(k);
    }
    if let Some(ms) = hold {
        cmd.env("MARSPOT_TEST_HOOK_HOLD_MS", ms.to_string());
    }
    cmd.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped());
    let mut child = cmd.spawn().unwrap();
    std::io::Write::write_all(child.stdin.as_mut().unwrap(), req.to_json().as_bytes()).unwrap();
    drop(child.stdin.take());
    let out = child.wait_with_output().unwrap();
    let took = start.elapsed();
    assert_eq!(out.status.code(), Some(0));
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    ((!text.trim().is_empty()).then(|| json::parse(text.trim()).unwrap().get("hookSpecificOutput").cloned().unwrap()), took)
}

pub fn send_input(to: &str, body: &str) -> Value {
    json::obj([("to", to.into()), ("message", body.into()), ("summary", "s".into())])
}
