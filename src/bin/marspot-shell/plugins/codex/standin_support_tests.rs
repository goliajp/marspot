//! The codex stand-in for tests against real session processes: built,
//! given a thread to resume, found in its pane, and its app-server
//! stopped afterwards.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::observe::Observation;
use marspot::pidtree::ProcId;

pub(super) fn now() -> Arc<Observation> {
    crate::observe::shared().fresh(crate::observe::NOW)
}

pub(super) fn shell_of(sid: u64) -> Option<ProcId> {
    now().session(sid).and_then(|s| s.shell)
}

pub(super) fn codex_in(sid: u64) -> Option<ProcId> {
    now().session(sid)?.find("codex").map(|p| p.row.id())
}

/// The compiled stand-in `codex` (bin/codex-standin/launcher.c) at `out`.
pub(super) fn build_standin(out: &Path) {
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("bin/codex-standin");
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
pub(super) fn write_rollout(home: &Path, thread: &str, cwd: &Path) {
    let dir = home.join("sessions/2026/11/28");
    fs::create_dir_all(&dir).unwrap();
    let meta = format!(
        "{{\"timestamp\":\"2026-11-28T00:00:00.000Z\",\"type\":\"session_meta\",\"payload\":{{\"id\":\"{thread}\",\"session_id\":\"{thread}\",\"cwd\":\"{}\",\"originator\":\"codex-tui\",\"cli_version\":\"0.171.0\"}}}}\n",
        cwd.display()
    );
    fs::write(dir.join(format!("rollout-2026-11-28T00-00-00-{thread}.jsonl")), meta).unwrap();
}

/// End the app-server the stand-in started for `home`, by its pid file,
/// when it is ours.
pub(super) fn stop_daemon(home: &Path, root: &Path) {
    let Ok(text) = fs::read_to_string(home.join("app-server-daemon/daemon.pid")) else { return };
    let Some(pid) = text.split(['{', ':', ',']).nth(2).and_then(|p| p.trim().parse::<i32>().ok()) else { return };
    if crate::plugins::pidtree::proc_cmdline(pid).is_some_and(|c| root.file_name().and_then(|n| n.to_str()).is_some_and(|n| c.contains(n))) {
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
}
