//! The built `marspot-peer run` against a stand-in control socket that
//! answers one `account.pick` with a fixed line: the command runs with
//! the account's home in its environment and exits with its own status;
//! a refusal for want of an account exits 75 with the reason and runs
//! nothing.  The commands are `sh` stand-ins, never an agent.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::mpsc;

struct Sandbox {
    dir: PathBuf,
}

impl Sandbox {
    fn new() -> Sandbox {
        // short: a unix socket path is limited to 104 bytes
        let dir = PathBuf::from(format!("/tmp/mpp-run-{}", marspot_peer::rand::hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        Sandbox { dir }
    }

    /// Answer the next request with `answer`; the request line comes back.
    fn answer(&self, answer: &'static str) -> mpsc::Receiver<String> {
        let listener = UnixListener::bind(self.dir.join("control.sock")).unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut line = String::new();
            BufReader::new(s.try_clone().unwrap()).read_line(&mut line).unwrap();
            tx.send(line).unwrap();
            s.write_all(answer.as_bytes()).unwrap();
            s.write_all(b"\n").unwrap();
        });
        rx
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_marspot-peer"))
            .arg("run")
            .args(args)
            .env("MARSPOT_STATE_DIR", &self.dir)
            .env("CLAUDE_CONFIG_DIR", "/inherited")
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn run_passes_the_commands_exit_status_and_sets_the_account() {
    let sb = Sandbox::new();
    let asked = sb.answer(r#"{"ok":true,"result":{"profile":4,"dir":"/h/.claude-profile-4","unset":"CLAUDE_CONFIG_DIR","env":[{"name":"CLAUDE_CONFIG_DIR","value":"/h/.claude-profile-4"}],"stop_at":95,"week_used":5,"model_limit":{"label":"fable","used":3}}}"#);
    let out = sb.run(&["--agent", "claude", "--model", "claude-fable-5-2", "--batch", "exp1", "--", "sh", "-c", "echo \"$CLAUDE_CONFIG_DIR\"; echo err >&2; exit 7"]);
    assert_eq!(out.status.code(), Some(7), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "/h/.claude-profile-4");
    // one line, before the command's own stderr
    assert_eq!(String::from_utf8_lossy(&out.stderr), "marspot-peer: claude-fable-5-2 → P4 (fable 3%, 7d 5%, stop-at 95%, batch exp1)\nerr\n");
    let line = asked.recv().unwrap();
    for part in [r#""op":"account.pick""#, r#""model":"claude-fable-5-2""#, r#""batch":"exp1""#, r#""ppid":"#] {
        assert!(line.contains(part), "{part}: {line}");
    }
}

#[test]
fn run_quiet_prints_nothing_of_its_own() {
    let sb = Sandbox::new();
    let _asked = sb.answer(r#"{"ok":true,"result":{"profile":2,"dir":"/h/.claude-profile-2","unset":"CLAUDE_CONFIG_DIR","env":[],"week_used":40}}"#);
    let out = sb.run(&["--agent", "claude", "--model", "opus", "--quiet", "--", "sh", "-c", "echo err >&2"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stderr), "err\n");
}

#[test]
fn run_on_the_default_home_drops_an_inherited_account() {
    let sb = Sandbox::new();
    let _asked = sb.answer(r#"{"ok":true,"result":{"profile":0,"dir":"/h/.claude","unset":"CLAUDE_CONFIG_DIR","env":[]}}"#);
    let out = sb.run(&["--agent", "claude", "--model", "opus", "--", "sh", "-c", "echo \"[${CLAUDE_CONFIG_DIR-unset}]\""]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "[unset]");
}

#[test]
fn run_without_an_account_exits_75_with_the_reason_and_runs_nothing() {
    let sb = Sandbox::new();
    let _asked = sb.answer(r#"{"ok":false,"error":"no_account","message":"no claude account can take fable-5-2 now; each takes work again: P1 at 2026-12-01T00:00:00+00:00 (fable-5-2 is at 96%, its stop is 95%)"}"#);
    let marker = sb.dir.join("ran");
    let cmd = format!("touch {}", marker.display());
    let out = sb.run(&["--agent", "claude", "--model", "claude-fable-5-2", "--stop-at", "95", "--", "sh", "-c", &cmd]);
    assert_eq!(out.status.code(), Some(75));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("no_account") && err.contains("P1") && err.contains("its stop is 95%"), "{err}");
    assert!(!marker.exists(), "the command ran");
}

#[test]
fn run_refuses_a_line_it_cannot_send_before_asking() {
    let sb = Sandbox::new();
    let long = "m".repeat(129);
    for args in [
        &["--agent", "gemini", "--model", "m", "--", "true"][..],
        &["--agent", "claude", "--", "true"],
        &["--agent", "claude", "--model", "m"],
        &["--agent", "claude", "--model", "m", "--stop-at", "0", "--", "true"],
        &["--agent", "claude", "--model", "fable 5", "--", "true"],
        &["--agent", "claude", "--model", &long, "--", "true"],
    ] {
        assert_eq!(sb.run(args).status.code(), Some(2), "{args:?}");
    }
}
