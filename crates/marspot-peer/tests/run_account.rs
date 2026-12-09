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
        self.answers(vec![answer.to_string()])
    }

    /// Answer the next requests with `answers`, one connection each; the
    /// request lines come back in order.
    fn answers(&self, answers: Vec<String>) -> mpsc::Receiver<String> {
        let listener = UnixListener::bind(self.dir.join("control.sock")).unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for answer in answers {
                let (mut s, _) = listener.accept().unwrap();
                let mut line = String::new();
                BufReader::new(s.try_clone().unwrap()).read_line(&mut line).unwrap();
                tx.send(line).unwrap();
                s.write_all(answer.as_bytes()).unwrap();
                s.write_all(b"\n").unwrap();
            }
        });
        rx
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut c = Command::new(env!("CARGO_BIN_EXE_marspot-peer"));
        c.arg("run").args(args).env("MARSPOT_STATE_DIR", &self.dir).env("CLAUDE_CONFIG_DIR", "/inherited").stdin(Stdio::null());
        c
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    /// Wait until `name` exists in the sandbox.
    fn wait_for(&self, name: &str) {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !self.dir.join(name).exists() {
            assert!(std::time::Instant::now() < until, "{name} never appeared");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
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

const PICKED_RUN: &str = r#"{"ok":true,"result":{"profile":5,"run":4242,"dir":"/h/.claude-profile-5","unset":"CLAUDE_CONFIG_DIR","env":[{"name":"CLAUDE_CONFIG_DIR","value":"/h/.claude-profile-5"}],"week_used":91}}"#;
const CLEARED: &str = r#"{"ok":true,"result":{"cleared":true}}"#;

/// An app that counts the run until it ends is told when the command
/// has ended, after its last output, and the run still exits with the
/// command's status.
#[test]
fn run_tells_the_app_when_the_command_ended() {
    let sb = Sandbox::new();
    let asked = sb.answers(vec![PICKED_RUN.into(), CLEARED.into()]);
    let marker = sb.dir.join("ended");
    let cmd = format!("echo \"$CLAUDE_CONFIG_DIR\"; touch {}; exit 9", marker.display());
    let out = sb.run(&["--agent", "claude", "--model", "opus", "--quiet", "--", "sh", "-c", &cmd]);
    assert_eq!(out.status.code(), Some(9), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "/h/.claude-profile-5");
    assert!(asked.recv().unwrap().contains(r#""op":"account.pick""#));
    let done = asked.recv_timeout(std::time::Duration::from_secs(5)).expect("account.done was sent");
    assert!(done.contains(r#""op":"account.done""#) && done.contains(r#""run":4242"#), "{done}");
    assert!(marker.exists(), "the command ran to its end");
}

/// An older app that does not know `account.done` refuses it; the run
/// ends with the command's status all the same, saying nothing of it.
#[test]
fn run_ends_as_the_command_did_when_the_app_refuses_the_report() {
    let sb = Sandbox::new();
    let _asked = sb.answers(vec![PICKED_RUN.into(), r#"{"ok":false,"error":"bad_request","message":"unknown op `account.done`"}"#.into()]);
    let out = sb.run(&["--agent", "claude", "--model", "opus", "--quiet", "--", "sh", "-c", "exit 4"]);
    assert_eq!(out.status.code(), Some(4));
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
}

/// A command ended by a signal ends the run by the same signal, after
/// the app was told.
#[test]
fn run_ends_by_the_commands_signal() {
    use std::os::unix::process::ExitStatusExt;
    let sb = Sandbox::new();
    let asked = sb.answers(vec![PICKED_RUN.into(), CLEARED.into()]);
    let out = sb.run(&["--agent", "claude", "--model", "opus", "--quiet", "--", "sh", "-c", "kill -TERM $$"]);
    assert_eq!(out.status.signal(), Some(15), "{:?}", out.status);
    asked.recv().unwrap();
    assert!(asked.recv_timeout(std::time::Duration::from_secs(5)).unwrap().contains(r#""run":4242"#));
}

/// Eight accounts' reasons reach the caller whole, however long.
#[test]
fn run_without_an_account_prints_every_accounts_reason() {
    let sb = Sandbox::new();
    let each: Vec<String> = (1..=8).map(|n| format!("P{n} at 2026-12-03T00:00:00+00:00 (opus is at 96%, its stop is 95%)")).collect();
    let message = format!("no claude account can take opus now, and no other model is used instead; each takes work again: {}", each.join(", "));
    let _asked = sb.answers(vec![format!(r#"{{"ok":false,"error":"no_account","message":"{message}"}}"#)]);
    let out = sb.run(&["--agent", "claude", "--model", "opus", "--", "true"]);
    assert_eq!(out.status.code(), Some(75));
    assert_eq!(String::from_utf8_lossy(&out.stderr), format!("marspot-peer run: no_account: {message}\n"));
}

/// A termination sent to the run reaches the command, which ends as it
/// chooses; the run ends with its status and the app is told.
#[test]
fn run_passes_a_termination_on_to_the_command() {
    let sb = Sandbox::new();
    let asked = sb.answers(vec![PICKED_RUN.into(), CLEARED.into()]);
    let cmd = noting(&sb, "TERM");
    let mut run = sb.command(&["--agent", "claude", "--model", "opus", "--quiet", "--", "sh", "-c", &cmd]).spawn().unwrap();
    sb.wait_for("ready");
    // SAFETY: a signal to the run this test started
    unsafe { marspot_sys::kill(run.id() as i32, marspot_sys::SIGTERM) };
    let status = run.wait().unwrap();
    assert_eq!(status.code(), Some(3), "{status:?}");
    assert_eq!(std::fs::read_to_string(sb.dir.join("got")).unwrap(), "TERM\n");
    asked.recv().unwrap();
    assert!(asked.recv_timeout(std::time::Duration::from_secs(5)).unwrap().contains(r#""run":4242"#));
}

/// A command that notes `sig` in `got` and exits 3 when it gets it, and
/// exits 9 by itself after five seconds.
fn noting(sb: &Sandbox, sig: &str) -> String {
    let d = sb.dir.display();
    format!("trap 'echo {sig} >> {d}/got; exit 3' {sig}; touch {d}/ready; i=0; while [ $i -lt 100 ]; do sleep 0.05; i=$((i+1)); done; exit 9")
}

/// An interrupt, quit or user signal a process sends the run reaches
/// the command too.
#[test]
fn run_passes_on_what_a_process_sends_it() {
    for (sig, name) in [(marspot_sys::SIGINT, "INT"), (marspot_sys::SIGQUIT, "QUIT"), (marspot_sys::SIGUSR1, "USR1"), (marspot_sys::SIGUSR2, "USR2")] {
        let sb = Sandbox::new();
        let _asked = sb.answers(vec![PICKED_RUN.into(), CLEARED.into()]);
        let mut run = sb.command(&["--agent", "claude", "--model", "opus", "--quiet", "--", "sh", "-c", &noting(&sb, name)]).spawn().unwrap();
        sb.wait_for("ready");
        // SAFETY: a signal to the run this test started
        unsafe { marspot_sys::kill(run.id() as i32, sig) };
        let status = run.wait().unwrap();
        assert_eq!(status.code(), Some(3), "{name}: {status:?}");
        assert_eq!(std::fs::read_to_string(sb.dir.join("got")).unwrap(), format!("{name}\n"));
    }
}

/// On a terminal, an interrupt typed there is the terminal's to give:
/// the run does not pass it on, so a command that left the terminal's
/// foreground group never gets it.  The hangup the terminal sends the
/// run alone, as its session's leader, is passed on.
#[test]
fn run_on_a_terminal_leaves_its_interrupt_to_it_and_passes_its_hangup() {
    use std::os::fd::{FromRawFd, OwnedFd};
    use std::os::unix::process::CommandExt;
    let sb = Sandbox::new();
    let _asked = sb.answers(vec![PICKED_RUN.into(), CLEARED.into()]);
    let d = sb.dir.display();
    let note = |what: &str| format!(r#"open(my $f, ">>", "{d}/got"); print $f "{what}\n"; close $f"#);
    let script = format!(
        r#"setpgrp(0, 0); $SIG{{INT}} = sub {{ {} }}; $SIG{{HUP}} = sub {{ {}; exit 4 }}; open(my $r, ">", "{d}/ready"); close $r; select(undef, undef, undef, 0.05) for 1..100; exit 9"#,
        note("INT"),
        note("HUP")
    );
    let (mut master, mut slave) = (0, 0);
    // SAFETY: out-parameters for two descriptors, the rest left default
    let r = unsafe { marspot_sys::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut()) };
    assert_eq!(r, 0, "openpty: {}", std::io::Error::last_os_error());
    // the run must not hold the terminal's other end open: closing it is the hangup
    // SAFETY: a descriptor just opened here
    unsafe { marspot_sys::fcntl(master, marspot_sys::F_SETFD, marspot_sys::FD_CLOEXEC) };
    // SAFETY: both just opened and owned here
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    let mut c = sb.command(&["--agent", "claude", "--model", "opus", "--quiet", "--", "perl", "-e", &script]);
    c.stdin(slave.try_clone().unwrap()).stdout(slave.try_clone().unwrap()).stderr(slave.try_clone().unwrap());
    // SAFETY: setsid and ioctl only, both async-signal-safe
    unsafe {
        c.pre_exec(|| {
            if marspot_sys::setsid() < 0 || marspot_sys::ioctl(0, marspot_sys::TIOCSCTTY as marspot_sys::c_ulong, 0) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut run = c.spawn().unwrap();
    drop((c, slave));
    sb.wait_for("ready");
    let mut m = std::fs::File::from(master);
    m.write_all(b"\x03").unwrap();
    // time for the interrupt to land, were it passed on
    std::thread::sleep(std::time::Duration::from_millis(500));
    drop(m);
    let status = run.wait().unwrap();
    assert_eq!(std::fs::read_to_string(sb.dir.join("got")).unwrap_or_default(), "HUP\n");
    assert_eq!(status.code(), Some(4), "{status:?}");
}
