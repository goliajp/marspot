//! A codex, gemini or kimi a person types at a real pane's shell is
//! read as started by hand, and every automatic row of its agent holds
//! that pane (B1–B3, C1, D1, D2 × P1).  The agents are stand-ins: a
//! program of the agent's name that waits.  A program marspot typed
//! itself is not a start by hand.

use std::fs;
use std::path::PathBuf;

use super::tests::{Host, ROWS};
use super::Guard;
use crate::plugins::codex::standin_support_tests::{now, shell_of};
use crate::plugins::l3_support_tests::{spawn_l3, until, Proxy, Root};
use crate::plugins::launches::{self, Seen};
use crate::plugins::pty_op::PtyIo;

/// A program called `name` in `bin` that waits until it is ended.
fn stand_in(bin: &std::path::Path, name: &str) {
    let src = bin.join("wait.c");
    fs::write(&src, "#include <unistd.h>\nint main(void) { for (;;) pause(); }\n").unwrap();
    let ok = std::process::Command::new("cc").arg("-o").arg(bin.join(name)).arg(&src).status().unwrap();
    assert!(ok.success(), "the stand-in builds");
}

#[test]
fn an_agent_typed_at_the_shell_holds_its_pane_against_every_automatic_row() {
    if std::env::var_os("MARSPOT_PTY_INTEGRATION").is_none() {
        eprintln!("SKIPPED: needs real session processes — set MARSPOT_PTY_INTEGRATION=1 (bin/test.sh does)");
        return;
    }
    let root = Root(PathBuf::from(format!("/tmp/msgd-{}", std::process::id())));
    let _ = fs::remove_dir_all(&root.0);
    let bin = root.0.join("bin");
    fs::create_dir_all(&bin).unwrap();
    for agent in ["codex", "gemini", "kimi"] {
        stand_in(&bin, agent);
    }
    let shell = marspot_term::test_env::shell_without_rc_files(&root.0, "/bin/zsh");
    let path = format!("{}:/usr/bin:/bin", bin.display());
    for (n, agent) in ["codex", "gemini", "kimi"].into_iter().enumerate() {
        let sid = u64::from(std::process::id()) * 100_000 + 30 + n as u64;
        let l3 = spawn_l3(sid, &shell, &path, &[]);
        until("the shell", || shell_of(sid));
        let mut seen = Seen::default();
        seen.end_pass(|_| true);
        let typed = |line: &str| Proxy::of(&l3).send(sid, line.as_bytes()).unwrap();

        // marspot typed it: claimed, not a start by hand
        let line = format!("{agent}\r");
        let launch = launches::Launch::of_line("cycle", sid, &line).expect("a line that starts the agent");
        launches::announce(&launch);
        typed(&line);
        let ours = until("marspot's agent", || now().session(sid)?.find(agent).map(|p| p.row.id()));
        assert_eq!(seen.saw(sid, agent, ours, "P2", false), None);
        unsafe { libc::kill(ours.pid, libc::SIGTERM) };
        until("it to end", || now().session(sid)?.find(agent).is_none().then_some(()));

        // the person typed it
        typed(&line);
        let id = until("the person's agent", || now().session(sid)?.find(agent).map(|p| p.row.id()));
        let source = until("how it started", || seen.saw(sid, agent, id, "P2", false));
        assert_eq!(source, "shell");
        let host = Host::default();
        let mut g = Guard::new(agent);
        g.screen = |_| None;
        g.saw(&host, sid, id, Some(2), Some(source), None);
        for (row, _) in ROWS.into_iter().filter(|(_, a)| *a == agent) {
            let mut p = g.person(sid, false, None);
            assert!(g.judge(&host, sid, row, Some(2), &mut p).is_none(), "{agent} {row:?}");
            let want = format!("agent={agent} row={} col=P1 verdict=hold why=started_by_hand", row.id());
            assert!(host.said("svc.switch.rule").iter().any(|l| l.contains(&want)), "{want}: {:?}", host.said("svc.switch.rule"));
        }
        unsafe { libc::kill(id.pid, libc::SIGTERM) };
        drop(l3);
    }
}
