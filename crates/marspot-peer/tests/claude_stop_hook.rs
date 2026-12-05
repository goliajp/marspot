//! The Claude Code `Stop` hook runs at the end of every turn of every
//! Claude session on the machine, so it must never be in the way: it
//! never prints a decision, always exits 0, and returns promptly
//! whatever state the message process is in.  Real processes: the
//! hook binary, the message process, sessions standing for agents.

#![cfg(target_os = "macos")]

mod common;

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{Fixture, eventually, listen, next, send};
use marspot_peer::envelope::{self, Header, Mode};
use marspot_peer::frame::{self, Priority};
use marspot_peer::panes;

const OWNER: &str = "/test-owner";

/// What one run of the hook did.
struct Run {
    code: Option<i32>,
    stdout: String,
    took: Duration,
}

/// The hook as Claude Code runs it, with `mail` as its message
/// process's directory; `took` lasts until its stdout closed.
fn hook(f: &Fixture, mail: &Path, input: &[u8]) -> Run {
    let start = Instant::now();
    let mut c = Command::new(env!("CARGO_BIN_EXE_marspot-peer"))
        .arg("claude-hook")
        .env("HOME", f.dir.join("home"))
        .env("MARSPOT_TEST_MAIL_DIR", mail)
        .env_remove("CLAUDE_CONFIG_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // past what the hook reads, it stops reading: not an error here
    let _ = c.stdin.take().unwrap().write_all(input);
    let out = c.wait_with_output().unwrap();
    Run { code: out.status.code(), stdout: String::from_utf8_lossy(&out.stdout).into_owned(), took: start.elapsed() }
}

fn assert_harmless(r: &Run, what: &str, within: Duration) {
    assert_eq!(r.code, Some(0), "{what}");
    assert_eq!(r.stdout, "", "{what}: no decision on stdout");
    assert!(r.took < within, "{what}: took {:?}", r.took);
}

fn stop(session: &str, transcript: Option<&Path>, text: &str) -> String {
    let t = transcript.map(|t| format!(r#","transcript_path":"{}""#, t.display())).unwrap_or_default();
    format!(r#"{{"hook_event_name":"Stop","session_id":"{session}","permission_mode":"bypassPermissions","last_assistant_message":"{text}"{t}}}"#)
}

/// Two sessions in panes 11 (`asker`) and 22 (`answerer`): their pids
/// and the asker's socket.
fn two_panes(f: &mut Fixture) -> (i32, i32, std::sync::mpsc::Receiver<String>, PathBuf) {
    let (a, b) = (f.agent().pid, f.agent().pid);
    let (sa, sb) = (f.dir.join("a.sock"), f.dir.join("b.sock"));
    let rx = listen(&sa);
    drop(listen(&sb));
    f.record(a, &sa);
    f.record(b, &sb);
    let me = std::process::id() as i32;
    let row = |name: &str, code: u16, pid: i32, s: &Path| {
        let address = panes::address_for(&f.dir, OWNER, code);
        format!(r#"{{"name":"{name}","pid":{pid},"socket":"{}","code":{code},"base":"{name}","agent":"claude","address":"{}"}}"#, s.display(), address.display())
    };
    let rows = [row("asker", 11, a, &sa), row("answerer", 22, b, &sb)].join(",");
    let text = format!(r#"{{"owner":"{OWNER}","pid":{me},"procStart":"{}","panes":[{rows}]}}"#, marspot_peer::proc::lstart(me).unwrap());
    common::write_whole(&panes::path_for(&f.sessions, OWNER), &text);
    f.ask(&format!(r#"{{"op":"panes","owner":"{OWNER}","open":[11,22]}}"#));
    (a, b, rx, sa)
}

fn outbox_lines(dir: &Path) -> usize {
    std::fs::read_to_string(dir.join("outbox.jsonl")).map_or(0, |t| t.lines().count())
}

/// Every way the input or the message process can be wrong: the hook
/// says nothing, exits 0, and a report it could not hand over waits in
/// the outbox rather than being lost.
#[test]
fn the_stop_hook_is_harmless_on_every_error_path() {
    let mut f = Fixture::new(10_000);
    let (_, b, _rx, _) = two_panes(&mut f);
    let mail = f.dir.join("mail");
    let quick = Duration::from_millis(1500);
    for (what, input) in [
        ("empty stdin", Vec::new()),
        ("malformed json", b"{\"hook_event_name\": \"Stop\", ".to_vec()),
        ("not text", vec![0xff, 0xfe, b'{']),
        ("huge stdin", vec![b' '; frame::MAX_LINE + 4096]),
        ("not a marspot session", stop("0b8c0e1a-0000-4000-8000-000000000000", None, "hi").into_bytes()),
    ] {
        assert_harmless(&hook(&f, &mail, &input), what, quick);
    }
    // a transcript nobody can read: the process reads what it can
    let locked = f.dir.join("locked.jsonl");
    std::fs::write(&locked, "{}\n").unwrap();
    std::fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o000)).unwrap();
    assert_harmless(&hook(&f, &mail, stop(&format!("s{b}"), Some(&locked), "x").as_bytes()), "unreadable transcript", quick);
    let missing = f.dir.join("missing.jsonl");
    assert_harmless(&hook(&f, &mail, stop(&format!("s{b}"), Some(&missing), "x").as_bytes()), "missing transcript", quick);
    f.ask(r#"{"op":"open"}"#);

    // no control socket at all, then one nobody listens on
    let empty = f.dir.join("nomail");
    std::fs::create_dir_all(&empty).unwrap();
    assert_harmless(&hook(&f, &empty, stop(&format!("s{b}"), None, "x").as_bytes()), "socket missing", quick);
    assert_eq!(outbox_lines(&empty), 1, "left for the next process");
    drop(UnixListener::bind(empty.join("ctl.sock")).unwrap());
    assert_harmless(&hook(&f, &empty, stop(&format!("s{b}"), None, "x").as_bytes()), "stale socket", quick);
    assert_eq!(outbox_lines(&empty), 2);

    // the message process itself killed outright
    f.mail.kill().unwrap();
    assert_harmless(&hook(&f, &mail, stop(&format!("s{b}"), None, "x").as_bytes()), "process down", quick);
    assert_eq!(outbox_lines(&mail), 1);
}

/// A message process that takes the connection and never reads: the
/// hook is back within its bound, its stdout closed, and the report,
/// too long for the socket's buffer, reaches the outbox afterwards.
#[test]
fn a_hung_message_process_holds_the_hook_for_its_bound_only() {
    let mut f = Fixture::new(10_000);
    let (_, b, _rx, _) = two_panes(&mut f);
    let hung = f.dir.join("hung");
    std::fs::create_dir_all(&hung).unwrap();
    let l = UnixListener::bind(hung.join("ctl.sock")).unwrap();
    std::thread::spawn(move || {
        let held: Vec<UnixStream> = l.incoming().flatten().collect();
        drop(held);
    });
    let long = "y".repeat(1 << 20);
    for text in ["short", long.as_str()] {
        let r = hook(&f, &hung, stop(&format!("s{b}"), None, text).as_bytes());
        assert_harmless(&r, "hung process", Duration::from_millis(400));
    }
    assert!(eventually(|| outbox_lines(&hung) == 2), "both reports wait in the outbox");
}

/// A message process that is only slow answers after the hook returned:
/// the report reaches it once, and nothing goes to the outbox.
#[test]
fn a_slow_message_process_gets_the_report_once() {
    let mut f = Fixture::new(10_000);
    let (_, b, _rx, _) = two_panes(&mut f);
    let slow = f.dir.join("slow");
    std::fs::create_dir_all(&slow).unwrap();
    let l = UnixListener::bind(slow.join("ctl.sock")).unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let mut line = String::new();
            BufReader::new(&c).read_line(&mut line).unwrap();
            std::thread::sleep(Duration::from_millis(500));
            let _ = (&c).write_all(b"{\"ok\":true,\"ids\":[]}\n");
            let _ = tx.send(line);
        }
    });
    let r = hook(&f, &slow, stop(&format!("s{b}"), None, "late").as_bytes());
    assert_harmless(&r, "slow process", Duration::from_millis(400));
    assert!(rx.recv_timeout(Duration::from_secs(3)).unwrap().contains("\"late\""));
    std::thread::sleep(Duration::from_millis(500));
    assert!(rx.try_recv().is_err(), "once");
    assert_eq!(outbox_lines(&slow), 0);
}

/// A hook kept off the processors between its fork and its exec, as a
/// busy host keeps it: the time counts against its hold, so it waits on
/// a hung message process only for what is left of it.
#[test]
fn a_hook_held_up_before_it_ran_waits_only_for_the_rest_of_its_hold() {
    use std::os::unix::process::CommandExt;
    let mut f = Fixture::new(10_000);
    let (_, b, _rx, _) = two_panes(&mut f);
    let hung = f.dir.join("hung");
    std::fs::create_dir_all(&hung).unwrap();
    let l = UnixListener::bind(hung.join("ctl.sock")).unwrap();
    std::thread::spawn(move || {
        let held: Vec<UnixStream> = l.incoming().flatten().collect();
        drop(held);
    });
    let (held_up, hold) = (Duration::from_millis(1000), 1000);
    let start = Instant::now();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_marspot-peer"));
    cmd.arg("claude-hook")
        .env("HOME", f.dir.join("home"))
        .env("MARSPOT_TEST_MAIL_DIR", &hung)
        .env("MARSPOT_TEST_HOOK_HOLD_MS", hold.to_string())
        .env_remove("CLAUDE_CONFIG_DIR")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // SAFETY: the child only sleeps, which makes no allocation and takes no lock
    unsafe {
        cmd.pre_exec(move || {
            std::thread::sleep(held_up);
            Ok(())
        })
    };
    let mut c = cmd.spawn().unwrap();
    let _ = c.stdin.take().unwrap().write_all(stop(&format!("s{b}"), None, "short").as_bytes());
    let out = c.wait_with_output().unwrap();
    let r = Run { code: out.status.code(), stdout: String::from_utf8_lossy(&out.stdout).into_owned(), took: start.elapsed() };
    // waiting a whole hold after the exec would take held_up + hold
    assert_harmless(&r, "held up", held_up + Duration::from_millis(hold / 2));
    assert!(eventually(|| outbox_lines(&hung) == 1), "the report waits in the outbox");
}

/// A session in a pane: with no open question the turn's end is
/// reported and nothing else happens; with one, its answer goes back to
/// the asking pane.  Either way the hook says nothing and exits 0.
#[test]
fn a_pane_sessions_stop_reports_and_stays_silent() {
    let mut f = Fixture::new(10_000);
    let (_, b, rx, sa) = two_panes(&mut f);
    let mail = f.dir.join("mail");
    let quick = Duration::from_millis(1500);
    assert_harmless(&hook(&f, &mail, stop(&format!("s{b}"), None, "idle").as_bytes()), "no open question", quick);
    assert!(rx.recv_timeout(Duration::from_millis(500)).is_err(), "nothing relayed");

    let from = format!("uds:{}", sa.display());
    let h = Header { from: from.clone(), from_name: Some("asker".into()), from_mode: Some(Mode::Bypass) };
    send(&panes::address_for(&f.dir, OWNER, 22), &frame::user_line(&envelope::encode(&h, "2+2?"), &from, Priority::Next, "q-s1"));
    let t = f.dir.join("tb.jsonl");
    std::fs::write(&t, r#"{"type":"attachment","attachment":{"type":"queued_command","origin":{"kind":"peer","msg_id":"q-s1"}}}"#.to_string() + "\n").unwrap();
    assert!(eventually(|| f.ask(r#"{"op":"open"}"#).get("open").unwrap().arr().iter().any(|m| m.str_at("phase") == Some("handed"))));
    assert_harmless(&hook(&f, &mail, stop(&format!("s{b}"), Some(&t), "four").as_bytes()), "open question", quick);
    let relayed = next(&rx);
    let body = envelope::parse(relayed.at(&["message", "content"]).and_then(|c| c.str()).unwrap()).unwrap().body;
    assert!(body.contains("q-s1") && body.ends_with("four"), "{body}");
}

/// p50 / p99 / max of `n` runs.
fn timings(n: usize, mut run: impl FnMut() -> Run) -> (Duration, Duration, Duration) {
    // the first exec of a fresh binary pays the system's code check once
    for _ in 0..10 {
        run();
    }
    let mut t: Vec<Duration> = (0..n)
        .map(|_| {
            let r = run();
            assert_eq!((r.code, r.stdout.as_str()), (Some(0), ""));
            r.took
        })
        .collect();
    t.sort();
    (t[n / 2], t[n * 99 / 100], t[n - 1])
}

/// 300 Stops of a session in no pane.  Run: `--run-ignored only -E 'test(stop_hook_bench)'`.
#[test]
#[ignore = "benchmark"]
fn stop_hook_bench_outside_marspot() {
    let f = Fixture::new(10_000);
    let input = stop("0b8c0e1a-0000-4000-8000-000000000000", None, "done");
    let (p50, p99, max) = timings(300, || hook(&f, &f.dir.join("mail"), input.as_bytes()));
    eprintln!("stop hook, no marspot session: p50 {p50:?} p99 {p99:?} max {max:?}");
    assert!(p99 <= Duration::from_millis(20), "p99 {p99:?}");
}

/// 300 Stops of a session in a pane with no open question, each
/// reported to a real message process.
#[test]
#[ignore = "benchmark"]
fn stop_hook_bench_in_a_pane() {
    let mut f = Fixture::new(10_000);
    let (_, b, _rx, _) = two_panes(&mut f);
    let input = stop(&format!("s{b}"), None, "done");
    let (p50, p99, max) = timings(300, || hook(&f, &f.dir.join("mail"), input.as_bytes()));
    eprintln!("stop hook, pane session: p50 {p50:?} p99 {p99:?} max {max:?}");
    assert!(p99 <= Duration::from_millis(20), "p99 {p99:?}");
    assert_eq!(outbox_lines(&f.dir.join("mail")), 0, "every report answered");
}
