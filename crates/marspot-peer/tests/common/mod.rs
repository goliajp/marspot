//! A message process for a stand-in shell (a `bash` that execs `sleep`
//! when told), with a home of its own so the session registry it reads
//! is the test's, and the sockets a test listens on.

#![allow(dead_code)]

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use marspot_peer::json::{self, Value};

pub struct Fixture {
    pub dir: PathBuf,
    /// The registry directory the message process reads.
    pub sessions: PathBuf,
    shell: Child,
    shell_in: Option<ChildStdin>,
    pub mail: Child,
    /// Processes standing for agent sessions, ended at drop.
    pub others: Vec<Child>,
    hello_ms: u64,
}

fn spawn_mail(dir: &Path, shell: u32, hello_ms: u64) -> Child {
    Command::new(env!("CARGO_BIN_EXE_marspot-peer"))
        .args(["mail", dir.join("mail").to_str().unwrap(), &shell.to_string()])
        .env("MARSPOT_TEST_MAIL_HELLO_MS", hello_ms.to_string())
        .env("MARSPOT_STATE_DIR", dir.join("state"))
        .env("HOME", dir.join("home"))
        .env_remove("CLAUDE_CONFIG_DIR")
        .stdin(Stdio::null())
        .spawn()
        .unwrap()
}

impl Fixture {
    pub fn new(hello_ms: u64) -> Fixture {
        let dir = PathBuf::from(format!("/tmp/mps-{}", marspot_peer::rand::hex(8)));
        std::fs::create_dir_all(dir.join("home").join(".claude").join("sessions")).unwrap();
        let sessions = dir.join("home").join(".claude").join("sessions").canonicalize().unwrap();
        let mut shell = Command::new("/bin/bash").args(["-c", "read x; exec /bin/sleep 600"]).stdin(Stdio::piped()).spawn().unwrap();
        let shell_in = shell.stdin.take();
        let mail = spawn_mail(&dir, shell.id(), hello_ms);
        let f = Fixture { dir, sessions, shell, shell_in, mail, others: Vec::new(), hello_ms };
        f.wait_for_ctl();
        f
    }

    fn wait_for_ctl(&self) {
        let until = Instant::now() + Duration::from_secs(10);
        while UnixStream::connect(self.dir.join("mail/ctl.sock")).is_err() {
            assert!(Instant::now() < until, "the control socket never answered");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Another message process for the same record, once this one ended.
    pub fn restart_mail(&mut self) {
        let _ = self.mail.wait();
        self.mail = spawn_mail(&self.dir, self.shell.id(), self.hello_ms);
        self.wait_for_ctl();
    }

    pub fn shell_pid(&self) -> i32 {
        self.shell.id() as i32
    }

    pub fn ask(&self, req: &str) -> Value {
        let mut s = UnixStream::connect(self.dir.join("mail/ctl.sock")).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
        s.write_all(format!("{req}\n").as_bytes()).unwrap();
        let mut line = String::new();
        BufReader::new(&s).read_line(&mut line).unwrap();
        let v = json::parse(&line).unwrap();
        assert_eq!(v.get("ok").and_then(Value::bool), Some(true), "{req} → {line}");
        v
    }

    /// The shell replaces its image, keeping its pid, and says hello.
    pub fn shell_execs_and_says_hello(&mut self) {
        self.shell_in.take().unwrap().write_all(b"go\n").unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            let out = Command::new("/bin/ps").args(["-o", "comm=", "-p", &self.shell_pid().to_string()]).output().unwrap();
            if String::from_utf8_lossy(&out.stdout).trim().ends_with("sleep") {
                break;
            }
            assert!(Instant::now() < until, "the shell never exec'd");
            std::thread::sleep(Duration::from_millis(10));
        }
        self.ask(&format!(r#"{{"op":"hello","pid":{}}}"#, self.shell_pid()));
    }

    /// A process standing for an agent session, and its identity.
    pub fn agent(&mut self) -> marspot_proc::ProcId {
        let c = Command::new("/bin/sleep").arg("600").spawn().unwrap();
        let id = marspot_proc::proc_id(c.id() as i32).unwrap();
        self.others.push(c);
        id
    }

    /// A registry record for session `pid` listening at `socket`.
    pub fn record(&self, pid: i32, socket: &Path) {
        let text = format!(
            r#"{{"pid":{pid},"sessionId":"s{pid}","procStart":"{}","messagingSocketPath":"{}"}}"#,
            marspot_peer::proc::lstart(pid).unwrap(),
            socket.display()
        );
        std::fs::write(self.sessions.join(format!("{pid}.json")), text).unwrap();
    }

    pub fn end(&mut self, pid: i32) {
        let c = self.others.iter_mut().find(|c| c.id() as i32 == pid).unwrap();
        c.kill().unwrap();
        c.wait().unwrap();
        let _ = std::fs::remove_file(self.sessions.join(format!("{pid}.json")));
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.mail.kill();
        let _ = self.mail.wait();
        for c in &mut self.others {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = self.shell.kill();
        let _ = self.shell.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A socket whose every line arrives on the receiver.
pub fn listen(path: &Path) -> Receiver<String> {
    let l = UnixListener::bind(path).unwrap();
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(c) = c else { return };
            let mut s = String::new();
            let _ = c.take(64 << 20).read_to_string(&mut s);
            for line in s.lines() {
                if tx.send(line.to_string()).is_err() {
                    return;
                }
            }
        }
    });
    rx
}

/// Write `line` to `path` and hang up.
pub fn send(path: &Path, line: &str) {
    let mut c = UnixStream::connect(path).unwrap();
    c.write_all(line.as_bytes()).unwrap();
}

pub fn next(rx: &Receiver<String>) -> Value {
    let line = rx.recv_timeout(Duration::from_secs(10)).expect("nothing arrived");
    json::parse(&line).unwrap()
}

/// Until `f` holds, for up to five seconds.
pub fn eventually(mut f: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(5);
    while !f() {
        if Instant::now() > until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}
