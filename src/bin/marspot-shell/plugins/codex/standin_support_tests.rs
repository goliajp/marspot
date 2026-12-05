//! The codex stand-in for tests against real session processes: built,
//! given a thread to resume, found in its pane, and its app-server
//! stopped afterwards.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::observe::Observation;
use marspot_proc::ProcId;

pub(crate) fn now() -> Arc<Observation> {
    crate::observe::shared().fresh(crate::observe::NOW)
}

pub(crate) fn shell_of(sid: u64) -> Option<ProcId> {
    now().session(sid).and_then(|s| s.shell)
}

pub(crate) fn codex_in(sid: u64) -> Option<ProcId> {
    now().session(sid)?.find("codex").map(|p| p.row.id())
}

/// The compiled stand-in `codex` (bin/codex-standin/launcher.c) at `out`.
pub(crate) fn build_standin(out: &Path) {
    let src = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")).join("bin/codex-standin");
    let py = std::process::Command::new("/bin/sh").args(["-c", "command -v python3"]).output().unwrap();
    let py = String::from_utf8(py.stdout).unwrap().trim().to_string();
    assert!(!py.is_empty(), "the stand-in needs python3 on PATH");
    let status = std::process::Command::new("cc")
        .arg("-O1")
        .arg(format!("-DPYTHON=\"{py}\""))
        .arg(format!("-DSTANDIN=\"{}\"", src.join("standin.py").display()))
        .arg("-o")
        .arg(out)
        .arg(src.join("launcher.c"))
        .status()
        .unwrap();
    assert!(status.success(), "the stand-in builds");
}

/// The thread's rollout, as codex writes its first line.
pub(crate) fn write_rollout(home: &Path, thread: &str, cwd: &Path) {
    let dir = home.join("sessions/2026/11/28");
    fs::create_dir_all(&dir).unwrap();
    let meta = format!(
        "{{\"timestamp\":\"2026-11-28T00:00:00.000Z\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{thread}\",\"session_id\":\"{thread}\",\"cwd\":\"{}\",\"originator\":\"codex-tui\",\"cli_version\":\"0.171.0\"}}}}\n",
        cwd.display()
    );
    fs::write(dir.join(format!("rollout-2026-11-28T00-00-00-{thread}.jsonl")), meta).unwrap();
}

/// The app-server the stand-in starts for `home` (it forks into a
/// session of its own, out of reach of the test's process group), ended
/// when this is dropped: at the end of the test and on a panic.
pub(crate) struct Daemon {
    home: PathBuf,
    root: PathBuf,
}

impl Daemon {
    pub(crate) fn of(home: &Path, root: &Path) -> Daemon {
        Daemon { home: home.to_path_buf(), root: root.to_path_buf() }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        stop_daemon(&self.home, &self.root);
    }
}

/// End the app-server the stand-in started for `home`, when it is ours,
/// and wait until it and the launcher in front of it are gone.
///
/// The stand-in makes the daemon's log directory and forks the daemon
/// with its signals held, so the directory is there only when a daemon
/// comes; without it nothing is started and there is nothing to wait
/// for.  The daemon records its pid as it starts (codex's own pid file
/// comes only once it listens), and a test that ends its codex soon
/// after it appears is done before then: a start under way is waited
/// for, as long as the stand-in waits for its daemon to answer.
fn stop_daemon(home: &Path, root: &Path) {
    use crate::plugins::pidtree;
    use std::time::{Duration, Instant};
    let dir = home.join("app-server-daemon");
    if !dir.exists() {
        return;
    }
    let calm = || !std::thread::panicking();
    let deadline = Instant::now() + Duration::from_secs(20);
    let pid = loop {
        if let Some(pid) = pid_in(&dir.join(STARTED)) {
            break pid;
        }
        if Instant::now() > deadline {
            assert!(!calm(), "a daemon was forked under {} and never started", dir.display());
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let name = root.file_name().and_then(|n| n.to_str()).expect("a named root");
    let ours = |p: i32| pidtree::proc_cmdline(p).is_some_and(|c| c.contains(name));
    // gone already, or the number is someone else's now
    let Some(id) = pidtree::proc_id(pid).filter(|_| ours(pid)) else { return };
    let launcher = pidtree::proc_row(pid).map(|r| r.ppid).filter(|&p| ours(p)).and_then(pidtree::proc_id);
    let _ = pidtree::signal(id, libc::SIGTERM);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !(gone(id) && launcher.is_none_or(gone)) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!((gone(id) && launcher.is_none_or(gone)) || !calm(), "the daemon {pid} or its launcher {launcher:?} outlived SIGTERM");
}

/// The pid file the stand-in's daemon writes as it starts.
const STARTED: &str = "standin-daemon.pid";

fn gone(id: ProcId) -> bool {
    crate::plugins::pidtree::proc_id(id.pid) != Some(id)
}

/// The pid in a daemon pid file, once one is written.
fn pid_in(file: &Path) -> Option<i32> {
    let text = fs::read_to_string(file).ok()?;
    text.split(['{', ':', ',']).nth(2).and_then(|p| p.trim().parse().ok())
}

/// A test that is done before the stand-in's app-server has written its
/// pid file (one that ends its codex soon after it appears) drops the
/// guard while that daemon is still starting; the daemon is ended all
/// the same, not left to outlive the test.  The daemon is held at a gate
/// just before its pid file, so the guard drops in exactly that state.
#[test]
fn a_daemon_still_starting_when_the_guard_drops_is_ended() {
    if std::env::var_os("MARSPOT_PTY_INTEGRATION").is_none() {
        eprintln!("SKIPPED: builds and runs the codex stand-in — set MARSPOT_PTY_INTEGRATION=1 (bin/test.sh does)");
        return;
    }
    use crate::plugins::l3_support_tests::{until, Root};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    use std::process::{Command, Stdio};
    let root = Root(PathBuf::from(format!("/tmp/msdg-{}", std::process::id())));
    let _ = fs::remove_dir_all(&root.0);
    let (bin, account) = (root.0.join("bin"), root.0.join("home/.codex-profile-1"));
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&account).unwrap();
    build_standin(&bin.join("codex"));
    let fifo = root.0.join("pid-gate");
    let c = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0, "mkfifo {}", fifo.display());
    let guard = Daemon::of(&account, &root.0);
    let mut tui = Command::new(bin.join("codex"))
        .env("CODEX_HOME", &account)
        .env("HOME", root.0.join("home"))
        .env("CODEX_STANDIN_PID_GATE", &fifo)
        .current_dir(&root.0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // a writer opens without blocking only once the daemon, listening,
    // waits at the gate; holding this end keeps it there
    let gate = until("the daemon at its gate", || fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&fifo).ok());
    let logs = account.join("app-server-daemon");
    let pid = pid_in(&logs.join(STARTED)).expect("the daemon records its pid before it listens");
    let id = crate::plugins::pidtree::proc_id(pid).expect("the daemon at its gate is alive");
    unsafe { libc::kill(tui.id() as i32, libc::SIGTERM) };
    tui.wait().unwrap();
    assert!(pid_in(&logs.join("daemon.pid")).is_none(), "the daemon is held before its pid file");
    drop(guard);
    drop(gate);
    if !gone(id) {
        let cmd = crate::plugins::pidtree::proc_cmdline(pid);
        let _ = crate::plugins::pidtree::signal(id, libc::SIGTERM);
        panic!("the daemon {pid} outlived its guard (its command line as read: {cmd:?})");
    }
}
