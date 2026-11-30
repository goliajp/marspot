//! A sandbox and a host process for the marspot-embed tests: the
//! example host, real session processes, and the stand-in agent.  No
//! real agent runs; every path the stand-in writes is under /tmp.

#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

pub const HOST: &str = "it-host";

fn target_dir() -> PathBuf {
    // target/<profile>/deps/<test binary>
    std::env::current_exe().unwrap().parent().unwrap().parent().unwrap().to_path_buf()
}

pub fn session_bin() -> PathBuf {
    target_dir().join("marspot-session")
}

fn host_bin() -> PathBuf {
    target_dir().join("examples/embed_host")
}

fn stand_in() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bin/_fake-embed-claude.py").canonicalize().unwrap()
}

/// One test's world under /tmp, removed with every process it started.
pub struct Sandbox {
    pub dir: PathBuf,
    /// the binary hosted sessions run
    pub bin: PathBuf,
    pub extra_env: Vec<(String, String)>,
}

impl Sandbox {
    pub fn new() -> Sandbox {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos() % 1_000_000_000;
        let dir = PathBuf::from(format!("/tmp/embed-it-{}-{n}", std::process::id()));
        for d in ["state", "home/.claude-profile-1", "work", "accounts"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        Sandbox { dir, bin: session_bin(), extra_env: Vec::new() }
    }

    pub fn state(&self) -> PathBuf {
        self.dir.join("state")
    }
    pub fn work(&self) -> PathBuf {
        self.dir.join("work")
    }
    pub fn log(&self) -> PathBuf {
        self.dir.join("agent.log")
    }
    pub fn hold(&self) -> PathBuf {
        self.dir.join("hold")
    }

    /// The stand-in's log lines of `kind` (`start`, `turn`).
    pub fn logged(&self, kind: &str) -> Vec<String> {
        let text = std::fs::read_to_string(self.log()).unwrap_or_default();
        text.lines().filter(|l| l.starts_with(&format!("{kind}\t"))).map(str::to_string).collect()
    }

    pub fn host(&self) -> Host {
        let mut cmd = Command::new(host_bin());
        cmd.args([HOST, self.state().to_str().unwrap(), self.bin.to_str().unwrap()])
            .env("HOME", self.dir.join("home"))
            // every registry the host reads or writes is the sandbox's
            .env_remove("CLAUDE_CONFIG_DIR")
            .env("MARSPOT_SHELL", "/bin/sh")
            .env("MARSPOT_TEST_AGENT_BIN", stand_in())
            .env("MARSPOT_ACCOUNTS_DIR", self.dir.join("accounts"))
            .env("FAKE_EMBED_LOG", self.log())
            .env("FAKE_EMBED_HOLD", self.hold())
            .env("FAKE_EMBED_PEER", target_dir().join("marspot-peer"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped());
        for (k, v) in &self.extra_env {
            cmd.env(k, v);
        }
        let mut child = cmd.spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut h = Host { child, stdin, lines: rx, seen: Vec::new() };
        let opened = h.wait_line(10, |l| l.starts_with("ok open") || l.starts_with("err open"));
        assert!(opened.starts_with("ok open"), "{opened}");
        h
    }

    /// The pid of session `id`'s process, from its entry.
    pub fn l3_pid(&self, id: u64) -> i32 {
        let text = std::fs::read_to_string(self.state().join(format!("sessions/{id}/entry.toml"))).unwrap();
        text.lines().find_map(|l| l.strip_prefix("pid = ")).unwrap().trim().parse().unwrap()
    }

    /// Every pid this sandbox's session processes and stand-ins took.
    fn pids(&self) -> Vec<i32> {
        let mut out: Vec<i32> = self.logged("start").iter().filter_map(|l| l.split('\t').nth(1)?.parse().ok()).collect();
        if let Ok(rd) = std::fs::read_dir(self.state().join("sessions")) {
            for e in rd.flatten() {
                let Ok(t) = std::fs::read_to_string(e.path().join("entry.toml")) else { continue };
                out.extend(t.lines().find_map(|l| l.strip_prefix("pid = ")?.trim().parse::<i32>().ok()));
            }
        }
        out
    }
}

pub fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only asks.
    pid > 1 && unsafe { marspot_sys::kill(pid, 0) } == 0
}

pub fn kill9(pid: i32) {
    // SAFETY: a pid this test's sandbox recorded.
    unsafe { marspot_sys::kill(pid, marspot_sys::SIGKILL) };
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        for pid in self.pids() {
            if alive(pid) {
                kill9(pid);
            }
        }
        if let Ok(rd) = std::fs::read_dir(self.state().join("sessions")) {
            for e in rd.flatten() {
                if let Ok(id) = e.file_name().to_string_lossy().parse::<u64>() {
                    let name = marspot_term::grid_shm::session_shm_name_in(&self.state(), id);
                    marspot_term::grid_shm::delete_session_regions(&name);
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub struct Host {
    pub child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    /// every line read so far
    pub seen: Vec<String>,
}

impl Host {
    pub fn pid(&self) -> i32 {
        self.child.id() as i32
    }

    /// The first line from now on that `f` accepts, within `secs`.
    pub fn wait_line(&mut self, secs: u64, f: impl Fn(&str) -> bool) -> String {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(l) => {
                    self.seen.push(l.clone());
                    if f(&l) {
                        return l;
                    }
                }
                Err(_) => panic!("no matching line within {secs} s; seen:\n{}", self.seen.join("\n")),
            }
        }
    }

    /// Where the lines read so far end, for [`Host::wait_from`].
    pub fn mark(&self) -> usize {
        self.seen.len()
    }

    /// The first line since `mark`, read already or still to come,
    /// that `f` accepts: for events of several sessions that may come
    /// in any order.
    pub fn wait_from(&mut self, mark: usize, secs: u64, f: impl Fn(&str) -> bool) -> String {
        if let Some(l) = self.seen[mark..].iter().find(|l| f(l)) {
            return l.clone();
        }
        self.wait_line(secs, f)
    }

    /// Send a command and return its answer line.
    pub fn cmd(&mut self, line: &str) -> String {
        writeln!(self.stdin, "{line}").unwrap();
        let cmd = line.split_whitespace().next().unwrap().to_string();
        self.wait_line(30, |l| l.starts_with(&format!("ok {cmd}")) || l.starts_with(&format!("err {cmd}")))
    }

    /// Start a session in the sandbox's work directory; its id.
    pub fn start(&mut self, sb: &Sandbox, name: &str) -> u64 {
        let a = self.cmd(&format!("start {name} {} 1 1 p", sb.work().display()));
        a.strip_prefix("ok start ").unwrap_or_else(|| panic!("{a}")).trim().parse().unwrap()
    }

    /// Wait for session `id`'s state to read `state` (a debug form).
    pub fn wait_state(&mut self, id: u64, state: &str, secs: u64) -> String {
        let want = format!("SessionState {{ s: SessionId({id}), state: {state}");
        self.wait_line(secs, |l| l.contains(&want))
    }

    pub fn kill9(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
