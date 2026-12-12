//! A sandbox and a host process for the marspot-embed tests: the
//! example host, real session processes, and the stand-in agent.  No
//! real agent runs; every path the stand-in writes is under /tmp.

#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

pub const HOST: &str = "it-host";

/// `target/<profile>`: the first directory above the test binary that
/// holds the session binary (the binary sits in `deps/` or, with the
/// newer build layout, deeper under `build/`).
fn target_dir() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    exe.ancestors().find(|d| d.join("marspot-session").is_file()).expect("a built marspot-session above the test binary").to_path_buf()
}

pub fn peer_bin() -> PathBuf {
    target_dir().join("marspot-peer")
}

pub fn session_bin() -> PathBuf {
    target_dir().join("marspot-session")
}

pub fn host_bin() -> PathBuf {
    target_dir().join("examples/embed_host")
}

/// An executable script at `at`.
fn script(at: &Path, body: &str) {
    std::fs::write(at, body).unwrap();
    let mut p = std::fs::metadata(at).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut p, 0o755);
    std::fs::set_permissions(at, p).unwrap();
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
        for d in ["state", "home/.claude-profile-1", "work", "accounts", "usage"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        // curl answers a token `t` with `usage/t.json` when there is one,
        // refuses it when there is a `usage/t.refused`, writing each call
        // down; the keychain has nothing
        let curl = format!(
            "#!/bin/sh\nc=$(cat)\nt=${{c#*Bearer }}\nt=${{t%%\\\"*}}\necho \"$t\" >> '{d}/curl.log'\n\
             [ -f '{d}/usage/'\"$t\".refused ] && {{ printf 'HTTP/2 401 \r\n\r\n{{}}\n401'; exit 0; }}\n\
             [ -f '{d}/usage/'\"$t\".json ] || exit 7\nprintf 'HTTP/2 200 \\r\\n\\r\\n'; cat '{d}/usage/'\"$t\".json; printf '\\n200'\n",
            d = dir.display()
        );
        script(&dir.join("curl"), &curl);
        script(&dir.join("security"), "#!/bin/sh\nexit 44\n");
        Sandbox { dir, bin: session_bin(), extra_env: Vec::new() }
    }

    /// Account `n` logged in under the sandbox's home, its usage read as
    /// `week` and `fable` used.
    pub fn login(&self, n: u8, week: u32, fable: u32) {
        let home = self.dir.join(format!("home/.claude-profile-{n}"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(".claude.json"), format!("{{\"oauthAccount\": {{\"emailAddress\": \"p{n}@example.test\"}}}}")).unwrap();
        let ends = (marspot_accounts::unix_now() + 3_600) * 1000;
        std::fs::write(home.join(".credentials.json"), format!(r#"{{"claudeAiOauth":{{"accessToken":"tok-{n}","expiresAt":{ends}}}}}"#)).unwrap();
        let body = format!(
            r#"{{"limits":[{{"kind":"weekly_all","percent":{week},"resets_at":"2099-01-01T00:00:00Z"}},
               {{"kind":"weekly_scoped","percent":{fable},"resets_at":"2099-01-01T00:00:00Z","scope":{{"model":{{"display_name":"Fable"}}}}}}]}}"#
        );
        std::fs::write(self.dir.join(format!("usage/tok-{n}.json")), body).unwrap();
    }

    /// The tokens the stand-in curl was asked with, in order.
    pub fn curl_calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("curl.log")).unwrap_or_default().lines().map(str::to_string).collect()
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

    /// The example host's command line.
    pub fn host_args(&self) -> Vec<String> {
        let mut out = vec![host_bin().to_string_lossy().into_owned(), HOST.to_string()];
        out.extend([self.state(), self.bin.clone()].map(|p| p.to_string_lossy().into_owned()));
        out
    }

    /// The host's environment: every registry it reads or writes is
    /// the sandbox's.  Removed: `CLAUDE_CONFIG_DIR`.
    pub fn host_env(&self) -> Vec<(String, String)> {
        let path = |p: PathBuf| p.to_string_lossy().into_owned();
        let mut env = vec![
            ("HOME".to_string(), path(self.dir.join("home"))),
            ("MARSPOT_SHELL".to_string(), "/bin/sh".to_string()),
            ("MARSPOT_TEST_AGENT_BIN".to_string(), path(stand_in())),
            ("MARSPOT_ACCOUNTS_DIR".to_string(), path(self.dir.join("accounts"))),
            ("FAKE_EMBED_LOG".to_string(), path(self.log())),
            ("FAKE_EMBED_HOLD".to_string(), path(self.hold())),
            ("FAKE_EMBED_PEER".to_string(), path(peer_bin())),
            ("MARSPOT_PEER_BIN".to_string(), path(peer_bin())),
            ("EMBED_HOST_CURL".to_string(), path(self.dir.join("curl"))),
            ("EMBED_HOST_KEYCHAIN".to_string(), path(self.dir.join("security"))),
        ];
        env.extend(self.extra_env.iter().cloned());
        env
    }

    pub fn host(&self) -> Host {
        let args = self.host_args();
        let mut cmd = Command::new(&args[0]);
        cmd.args(&args[1..]).env_remove("CLAUDE_CONFIG_DIR").envs(self.host_env()).stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        let stdin = child.stdin.take().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        Host::over(Some(child), Box::new(stdin), out)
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

/// [`kill9`], then wait until the process is gone.  A SIGKILL only
/// marks the process: one with a thread inside an uninterruptible wait
/// exits when that wait ends, and until then its pid answers and its
/// listening socket still takes connections.  While it exits,
/// `proc_pidinfo` already answers nothing for it, yet its descriptors
/// are still open (a session process still holds its directory's lock);
/// only a zombie has closed them all.
pub fn kill9_gone(pid: i32) {
    kill9(pid);
    let deadline = Instant::now() + Duration::from_secs(10);
    // gone, or a zombie its new parent has not reaped yet
    while alive(pid) && !marspot_proc::zombies().iter().any(|z| z.pid == pid) {
        assert!(Instant::now() < deadline, "pid {pid} still runs 10 s after its SIGKILL");
        std::thread::sleep(Duration::from_millis(5));
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("stand-in log:\n{}", std::fs::read_to_string(self.log()).unwrap_or_default());
        }
        for pid in self.pids() {
            if alive(pid) {
                kill9(pid);
            }
        }
        // a stand-in killed with SIGKILL leaves its inbox socket, named by its pid
        for l in self.logged("start") {
            if let Some(pid) = l.split('\t').nth(1) {
                let _ = std::fs::remove_file(format!("/tmp/cc-socks/ee-{pid}.sock"));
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
    pub child: Option<Child>,
    /// the host process, as its `ok open` line names it
    pub pid: i32,
    stdin: Box<dyn Write + Send>,
    lines: Receiver<String>,
    /// every line read so far
    pub seen: Vec<String>,
    /// lines before this one were matched past by [`Host::wait_line`]
    cursor: usize,
}

impl Host {
    /// A host that takes commands on `stdin` and answers on `out`, once
    /// it says it opened.
    pub fn over(child: Option<Child>, stdin: Box<dyn Write + Send>, out: impl BufRead + Send + 'static) -> Host {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for line in out.lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut h = Host { child, pid: 0, stdin, lines: rx, seen: Vec::new(), cursor: 0 };
        h.pid = h.opened(10);
        h
    }

    /// Wait for the next `ok open <pid>`; the pid.
    pub fn opened(&mut self, secs: u64) -> i32 {
        let opened = self.wait_line(secs, |l| l.starts_with("ok open") || l.starts_with("err open"));
        opened.strip_prefix("ok open ").unwrap_or_else(|| panic!("{opened}")).trim().parse().unwrap()
    }

    pub fn pid(&self) -> i32 {
        self.pid
    }

    /// Read lines until `f` accepts one, within `secs`; its index.
    fn read_until(&mut self, secs: u64, f: &dyn Fn(&str) -> bool) -> usize {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(left) {
                Ok(l) => {
                    self.seen.push(l);
                    if f(self.seen.last().unwrap()) {
                        return self.seen.len() - 1;
                    }
                }
                Err(_) => panic!("no matching line within {secs} s; seen:\n{}", self.seen.join("\n")),
            }
        }
    }

    /// The first line after the last one this matched that `f`
    /// accepts, read already (a command's answer may come after the
    /// events it caused) or still to come, within `secs`.
    pub fn wait_line(&mut self, secs: u64, f: impl Fn(&str) -> bool) -> String {
        let at = match self.seen[self.cursor..].iter().position(|l| f(l)) {
            Some(i) => self.cursor + i,
            None => self.read_until(secs, &f),
        };
        self.cursor = at + 1;
        self.seen[at].clone()
    }

    /// Where the lines read so far end, for [`Host::wait_from`].
    pub fn mark(&self) -> usize {
        self.seen.len()
    }

    /// The first line since `mark`, read already or still to come,
    /// that `f` accepts: for events of several sessions that may come
    /// in any order.  Leaves the cursor of [`Host::wait_line`] alone.
    pub fn wait_from(&mut self, mark: usize, secs: u64, f: impl Fn(&str) -> bool) -> String {
        if let Some(l) = self.seen[mark..].iter().find(|l| f(l)) {
            return l.clone();
        }
        let at = self.read_until(secs, &f);
        self.seen[at].clone()
    }

    /// Send a command and return its answer line, read from now on.
    pub fn cmd(&mut self, line: &str) -> String {
        writeln!(self.stdin, "{line}").unwrap();
        let cmd = line.split_whitespace().next().unwrap().to_string();
        let (ok, err) = (format!("ok {cmd}"), format!("err {cmd}"));
        let at = self.read_until(30, &|l: &str| l.starts_with(&ok) || l.starts_with(&err));
        self.seen[at].clone()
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

    /// [`Host::wait_state`] for one of several sessions whose events
    /// may come in any order, looking from `mark` on.
    pub fn wait_state_from(&mut self, mark: usize, id: u64, state: &str, secs: u64) -> String {
        let want = format!("SessionState {{ s: SessionId({id}), state: {state}");
        self.wait_from(mark, secs, |l| l.contains(&want))
    }

    /// Whether the host's output reaches its end within `secs`: no
    /// process the host started holds it open after the host is gone.
    pub fn output_ends_within(&mut self, secs: u64) -> bool {
        let deadline = Instant::now() + Duration::from_secs(secs);
        loop {
            match self.lines.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(l) => self.seen.push(l),
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return true,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => return false,
            }
        }
    }

    pub fn kill9(&mut self) {
        if let Some(c) = self.child.as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.kill9();
    }
}
