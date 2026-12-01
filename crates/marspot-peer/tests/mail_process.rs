//! The message process as a real process: started for a stand-in
//! shell (a `bash` that execs `sleep` when told), asked over its control
//! socket, killed, restarted, and left idle.

#![cfg(target_os = "macos")]

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use marspot_peer::json::{self, Value};

struct Fixture {
    dir: PathBuf,
    shell: Child,
    shell_in: Option<ChildStdin>,
    mail: Option<Child>,
}

impl Fixture {
    fn new() -> Fixture {
        let dir = PathBuf::from(format!("/tmp/mpm-{}", marspot_peer::rand::hex(8)));
        std::fs::create_dir_all(&dir).unwrap();
        // bash, not /bin/sh: that one execs the shell it stands for, an
        // exec of its own the message process would see
        let mut shell = Command::new("/bin/bash").args(["-c", "read x; exec /bin/sleep 600"]).stdin(Stdio::piped()).spawn().unwrap();
        let shell_in = shell.stdin.take();
        Fixture { dir, shell, shell_in, mail: None }
    }

    fn shell_pid(&self) -> i32 {
        self.shell.id() as i32
    }

    fn ctl(&self) -> PathBuf {
        self.dir.join("ctl.sock")
    }

    /// A message process for this record, not waited for.
    fn spawn(&self, hello_ms: u64) -> Child {
        Command::new(env!("CARGO_BIN_EXE_marspot-peer"))
            .args(["mail", self.dir.to_str().unwrap(), &self.shell_pid().to_string()])
            .env("MARSPOT_TEST_MAIL_HELLO_MS", hello_ms.to_string())
            .env("MARSPOT_STATE_DIR", self.dir.join("state"))
            .stdin(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    /// Start the message process with `hello_ms` for a new image's hello,
    /// and wait for its socket to answer.
    fn start(&mut self, hello_ms: u64) {
        self.mail = Some(self.spawn(hello_ms));
        let until = Instant::now() + Duration::from_secs(10);
        while UnixStream::connect(self.ctl()).is_err() {
            assert!(Instant::now() < until, "the control socket never answered");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn mail_pid(&self) -> i32 {
        self.mail.as_ref().unwrap().id() as i32
    }

    fn ask(&self, req: &str) -> Value {
        let mut s = UnixStream::connect(self.ctl()).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s.write_all(format!("{req}\n").as_bytes()).unwrap();
        let mut line = String::new();
        BufReader::new(&s).read_line(&mut line).unwrap();
        json::parse(&line).unwrap()
    }

    /// The shell replaces its image, keeping its pid.
    fn shell_execs(&mut self) {
        let mut w = self.shell_in.take().unwrap();
        w.write_all(b"go\n").unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        while !comm_is(self.shell_pid(), "sleep") {
            assert!(Instant::now() < until, "the shell never exec'd");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn exited_within(&mut self, limit: Duration) -> Option<ExitStatus> {
        let child = self.mail.as_mut().unwrap();
        let until = Instant::now() + limit;
        loop {
            if let Some(s) = child.try_wait().unwrap() {
                return Some(s);
            }
            if Instant::now() > until {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn open_ids(&self) -> Vec<(String, String)> {
        let v = self.ask(r#"{"op":"open"}"#);
        v.get("open").unwrap().arr().iter().map(|m| (m.str_at("id").unwrap().to_string(), m.str_at("phase").unwrap().to_string())).collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(mut m) = self.mail.take() {
            let _ = m.kill();
            let _ = m.wait();
        }
        let _ = self.shell.kill();
        let _ = self.shell.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn comm_is(pid: i32, name: &str) -> bool {
    let out = Command::new("/bin/ps").args(["-o", "comm=", "-p", &pid.to_string()]).output().unwrap();
    String::from_utf8_lossy(&out.stdout).trim().ends_with(name)
}

fn gone(p: &Path) -> bool {
    !p.exists()
}

#[test]
fn it_serves_names_itself_and_stops_when_asked() {
    let mut f = Fixture::new();
    f.start(30_000);
    let st = f.ask(r#"{"op":"status"}"#);
    assert_eq!(st.get("ok").and_then(Value::bool), Some(true), "{st:?}");
    assert_eq!(st.get("pid").and_then(Value::i64), Some(i64::from(f.mail_pid())));
    assert_eq!(st.get("parent").and_then(Value::i64), Some(i64::from(f.shell_pid())));
    let pid_file = std::fs::read_to_string(f.dir.join("mail.pid")).unwrap();
    let mut words = pid_file.split_whitespace();
    assert_eq!(words.next(), Some(f.mail_pid().to_string().as_str()));
    assert!(words.next().and_then(|s| s.parse::<u64>().ok()).is_some_and(|s| s > 0), "{pid_file:?}");
    let sent = f.ask(r#"{"op":"submit","from":"a#1","to":"b#2","body":"hello"}"#);
    let id = sent.str_at("id").unwrap().to_string();
    assert_eq!(id.len(), 36, "a uuid when the sender gave none: {sent:?}");
    assert!(sent.str_at("status").unwrap().contains("b#2"));
    let bad = f.ask(r#"{"op":"submit","id":"../x","from":"a#1","to":"b#2","body":"x"}"#);
    assert_eq!(bad.get("ok").and_then(Value::bool), Some(false));
    let unknown = f.ask(r#"{"op":"report","input":"teleport"}"#);
    assert_eq!(unknown.get("ok").and_then(Value::bool), Some(false));
    assert_eq!(f.ask(r#"{"op":"stop"}"#).get("ok").and_then(Value::bool), Some(true));
    let status = f.exited_within(Duration::from_secs(5)).expect("it stopped");
    assert!(status.success());
    assert!(gone(&f.ctl()) && gone(&f.dir.join("mail.pid")), "it removes what names it");
    assert!(f.dir.join("open.snapshot").exists());
}

#[test]
fn it_ends_with_its_shell() {
    let mut f = Fixture::new();
    f.start(30_000);
    f.shell.kill().unwrap();
    f.shell.wait().unwrap();
    assert!(f.exited_within(Duration::from_secs(5)).is_some_and(|s| s.success()));
    assert!(gone(&f.ctl()) && gone(&f.dir.join("mail.pid")));
}

#[test]
fn killed_and_started_again_it_has_every_open_message() {
    let mut f = Fixture::new();
    f.start(30_000);
    f.ask(r#"{"op":"submit","id":"q-1","from":"a#1","to":"b#2","body":"one"}"#);
    f.ask(r#"{"op":"submit","id":"q-2","from":"a#1","to":"b#2","body":"two"}"#);
    f.ask(r#"{"op":"report","input":"hand_ok","id":"q-2","session":"s1"}"#);
    f.ask(r#"{"op":"report","input":"turn_started","pane":"b#2","turn":"t1","ids":["q-2"]}"#);
    let before = f.open_ids();
    assert_eq!(before, [("q-1".to_string(), "accepted".to_string()), ("q-2".to_string(), "started".to_string())]);
    let mut m = f.mail.take().unwrap();
    m.kill().unwrap();
    m.wait().unwrap();
    assert!(f.ctl().exists(), "kill -9 leaves the socket file");
    f.start(30_000);
    assert_eq!(f.open_ids(), before, "replayed");
    let st = f.ask(r#"{"op":"status"}"#);
    assert_eq!(st.get("effects").and_then(Value::i64), Some(1), "q-1's attempt was cut short: one lookup asked for");
    let ended = f.ask(r#"{"op":"report","input":"turn_ended","pane":"b#2","turn":"t1","text":"the answer"}"#);
    assert_eq!(ended.get("ok").and_then(Value::bool), Some(true));
    let phases: Vec<String> = f.open_ids().into_iter().map(|(_, p)| p).collect();
    assert_eq!(phases.iter().filter(|p| *p == "answered").count(), 1, "{phases:?}");
}

#[test]
fn a_new_image_that_says_hello_keeps_it() {
    for hello_first in [false, true] {
        let mut f = Fixture::new();
        f.start(1_500);
        let hello = format!(r#"{{"op":"hello","pid":{}}}"#, f.shell_pid());
        if hello_first {
            let h = f.ask(&hello);
            assert_eq!(h.get("ok").and_then(Value::bool), Some(true));
            assert_eq!(h.get("proto").and_then(Value::i64), Some(marspot_peer::mail::run::PROTO));
            let exe = marspot_peer::mail::run::exe_id(Path::new(env!("CARGO_BIN_EXE_marspot-peer")));
            assert_eq!(h.str_at("exe"), exe.as_deref(), "names the binary it runs");
            f.shell_execs();
        } else {
            f.shell_execs();
            std::thread::sleep(Duration::from_millis(200));
            assert_eq!(f.ask(r#"{"op":"status"}"#).get("awaiting_hello").and_then(Value::bool), Some(true));
            assert_eq!(f.ask(&hello).get("ok").and_then(Value::bool), Some(true));
        }
        assert!(f.exited_within(Duration::from_millis(2_500)).is_none(), "hello_first={hello_first}: still serving");
        let st = f.ask(r#"{"op":"status"}"#);
        assert_eq!(st.get("awaiting_hello").and_then(Value::bool), Some(false));
    }
}

#[test]
fn a_new_image_that_never_says_hello_has_it_clean_up_and_go() {
    let mut f = Fixture::new();
    f.start(1_000);
    let wrong = f.ask(r#"{"op":"hello","pid":1}"#);
    assert_eq!(wrong.get("ok").and_then(Value::bool), Some(false), "a hello from another process counts for nothing");
    f.shell_execs();
    assert!(f.exited_within(Duration::from_secs(5)).is_some_and(|s| s.success()));
    assert!(gone(&f.ctl()) && gone(&f.dir.join("mail.pid")));
    assert!(marspot_peer::proc::alive(f.shell_pid()), "the shell is untouched");
}

#[test]
fn a_hello_that_matches_no_exec_does_not_excuse_a_later_one() {
    let mut f = Fixture::new();
    f.start(1_000);
    let hello = format!(r#"{{"op":"hello","pid":{}}}"#, f.shell_pid());
    assert_eq!(f.ask(&hello).get("ok").and_then(Value::bool), Some(true));
    std::thread::sleep(Duration::from_millis(1_300));
    f.shell_execs();
    assert!(f.exited_within(Duration::from_secs(5)).is_some_and(|s| s.success()), "a stale hello is not this exec's");
    assert!(gone(&f.ctl()));
}

#[test]
fn a_second_one_for_the_same_record_refuses_to_start() {
    let mut f = Fixture::new();
    f.start(30_000);
    let out = f.spawn(30_000).wait_with_output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("already serves"));
    assert_eq!(f.ask(r#"{"op":"status"}"#).get("ok").and_then(Value::bool), Some(true));
}

/// CPU time and wakeups of `pid` so far.
fn usage(pid: i32) -> (u64, u64) {
    let mut info = std::mem::MaybeUninit::<marspot_sys::rusage_info_v4>::zeroed();
    // SAFETY: the buffer is a rusage_info_v4, the flavor asked for.
    let rc = unsafe { marspot_sys::proc_pid_rusage(pid, marspot_sys::RUSAGE_INFO_V4, info.as_mut_ptr().cast()) };
    assert_eq!(rc, 0);
    // SAFETY: filled by the call above.
    let i = unsafe { info.assume_init() };
    (i.ri_user_time + i.ri_system_time, i.ri_pkg_idle_wkups + i.ri_interrupt_wkups)
}

#[test]
fn idle_it_does_not_wake() {
    let mut f = Fixture::new();
    f.start(30_000);
    f.ask(r#"{"op":"status"}"#);
    std::thread::sleep(Duration::from_secs(1));
    let (cpu0, wake0) = usage(f.mail_pid());
    std::thread::sleep(Duration::from_secs(10));
    let (cpu1, wake1) = usage(f.mail_pid());
    let (cpu, wakes) = (cpu1 - cpu0, wake1 - wake0);
    eprintln!("idle 10 s: cpu {cpu} (mach units), wakeups {wakes}");
    assert!(wakes <= 2, "{wakes} wakeups in 10 s idle");
    assert!(cpu < 1_000_000, "{cpu} of cpu in 10 s idle");
}

/// The record's lines: each whole and readable.
fn record_lines(dir: &Path) -> Vec<marspot_peer::mail::event::Event> {
    let mut out = Vec::new();
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "log")).collect();
    files.sort();
    for p in files {
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.ends_with('\n'), "{} ends mid-line", p.display());
        for line in text.lines() {
            out.push(marspot_peer::mail::event::Event::parse(line).unwrap_or_else(|| panic!("unreadable line {line:?}")));
        }
    }
    out
}

#[test]
fn two_started_at_once_for_one_record_leave_one_writer_and_the_record_whole() {
    let mut f = Fixture::new();
    f.start(30_000);
    for i in 0..100 {
        f.ask(&format!(r#"{{"op":"submit","id":"m-{i}","from":"external:t","to":"b#2","body":"{}"}}"#, "z".repeat(512)));
    }
    f.ask(r#"{"op":"stop"}"#);
    assert!(f.exited_within(Duration::from_secs(5)).is_some());
    f.mail = None;
    let mut sent = 100;
    for round in 0..4 {
        let (mut a, mut b) = (f.spawn(30_000), f.spawn(30_000));
        let until = Instant::now() + Duration::from_secs(10);
        let loser = loop {
            if let Some(s) = a.try_wait().unwrap() {
                break (s, a, b);
            }
            if let Some(s) = b.try_wait().unwrap() {
                break (s, b, a);
            }
            assert!(Instant::now() < until, "round {round}: neither went");
            std::thread::sleep(Duration::from_millis(10));
        };
        let (status, lost, won) = loser;
        assert!(!status.success(), "round {round}: the one that went was refused");
        let err = lost.wait_with_output().unwrap().stderr;
        assert!(String::from_utf8_lossy(&err).contains("already serves"), "round {round}: {}", String::from_utf8_lossy(&err));
        f.mail = Some(won);
        let until = Instant::now() + Duration::from_secs(10);
        while UnixStream::connect(f.ctl()).is_err() {
            assert!(Instant::now() < until, "round {round}: the writer never answered");
            std::thread::sleep(Duration::from_millis(20));
        }
        let r = f.ask(&format!(r#"{{"op":"submit","id":"r-{round}","from":"external:t","to":"b#2","body":"after"}}"#));
        assert_eq!(r.get("ok").and_then(Value::bool), Some(true), "{r:?}");
        sent += 1;
        f.ask(r#"{"op":"stop"}"#);
        assert!(f.exited_within(Duration::from_secs(5)).is_some_and(|s| s.success()));
        f.mail = None;
        let accepted = record_lines(&f.dir).iter().filter(|e| matches!(e.ev, marspot_peer::mail::event::Ev::Accepted { .. })).count();
        assert_eq!(accepted, sent, "round {round}: every message on record once");
    }
}
