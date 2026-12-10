//! What a pane holds, read from a real session process: the claude the
//! switch took down still alive, a new claude under the pane's shell,
//! the bare shell, and the pane closed.

use super::*;
use crate::plugins::claudecode::cycle_relaunch::pane_now;
use crate::plugins::pty_op::PtyIo;
use crate::plugins::l3_support_tests::{spawn_l3, until, Proxy, Root};

fn now() -> Arc<crate::observe::Observation> {
    crate::observe::shared().fresh(crate::observe::NOW)
}

/// A claude that ran and is gone: the one a switch took down.
fn gone_claude() -> pidtree::ProcId {
    use std::os::unix::process::CommandExt;
    let mut c = std::process::Command::new("/bin/sleep").arg0("claude").arg("60").spawn().unwrap();
    let id = pidtree::proc_id(c.id() as i32).unwrap();
    c.kill().unwrap();
    c.wait().unwrap();
    id
}

#[test]
fn the_pane_is_read_from_the_process_table() {
    if std::env::var_os("MARSPOT_PTY_INTEGRATION").is_none() {
        eprintln!("SKIPPED: needs real session processes — set MARSPOT_PTY_INTEGRATION=1 (bin/test.sh does)");
        return;
    }
    let root = Root(PathBuf::from(format!("/tmp/mspn-{}", std::process::id())));
    let _ = fs::remove_dir_all(&root.0);
    let (bin, home, state) = (root.0.join("bin"), root.0.join("home"), root.0.join("state"));
    for d in [&bin, &home, &state] {
        fs::create_dir_all(d).unwrap();
    }
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", &state).set("HOME", &home);
    fs::write(bin.join("claude"), "#!/bin/bash\nexec -a claude /bin/sleep 600\n").unwrap();
    fs::set_permissions(bin.join("claude"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let shell = marspot_term::test_env::shell_without_rc_files(&root.0, "/bin/zsh");
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let sid = u64::from(std::process::id()) * 100_000 + 2;
    let l3 = spawn_l3(sid, &shell, &path, &[]);
    let at = until("the shell", || now().session(sid).and_then(|s| s.shell));
    let old = gone_claude();

    // the old claude still alive: claude is in the pane
    assert_eq!(pane_now(sid, live_claude()), Pane::Claude);
    // it is gone and nothing runs under the shell
    assert_eq!(pane_now(sid, old), Pane::Shell(at.pid));

    // a new claude under the shell
    Proxy::of(&l3).send(sid, b"claude\r").unwrap();
    until("the new claude", || (pane_now(sid, old) == Pane::Claude).then_some(()));
    let new = now().session(sid).and_then(|s| s.find("claude").map(|p| p.row.id())).expect("the new claude is observed");
    unsafe { libc::kill(new.pid, libc::SIGKILL) };
    until("the bare shell again", || (pane_now(sid, old) == Pane::Shell(at.pid)).then_some(()));

    // the pane closed
    drop(l3);
    until("the pane to be gone", || (pane_now(sid, old) == Pane::Gone).then_some(()));
}
