//! A pane whose shell starts slowly, or never, against real
//! `marspot-session` processes whose trampoline is a stand-in.

use super::*;
use crate::boot_assembly_tests::Sandbox;
use crate::shadows::tests::sandbox;
use crate::window_state_tests::{app_in, win};
use marspot_term::session_start::{BOOT, SHELL};

/// A script at a path of its own in the sandbox, which the session runs
/// as the trampoline of its shell with the trampoline's argv and pipe.
fn trampoline(sb: &mut Sandbox, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let p = sb.dir().join("trampoline");
    std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    sb.set("MARSPOT_TEST_PTY_TRAMPOLINE", &p.to_string_lossy());
}

fn log(sb: &Sandbox) -> String {
    std::fs::read_to_string(sb.dir().join("logs/marspot.log")).unwrap_or_default()
}

/// Start a pane and wait for its spawn to land, at most `within`: the
/// outcome and when it landed.
fn start(within: Duration) -> (u64, Pane, Option<SpawnOutcome>, Duration) {
    let (tx, rx) = marspot_term::mailbox::channel();
    let sid = marspot_term::session_registry::allocate_next_session_id().unwrap();
    let t = Instant::now();
    let pane = spawn_l3_pane_async(60, 16, sid, String::new(), &tx);
    loop {
        match rx.recv_timeout(within.saturating_sub(t.elapsed())) {
            Ok(CoreEvent::L3SpawnFinished(s, o)) if s == sid => return (sid, pane, Some(o), t.elapsed()),
            Ok(_) => {}
            Err(_) => return (sid, pane, None, t.elapsed()),
        }
    }
}

/// A shell whose trampoline loads for longer than the core gives the
/// session process itself: the session is reachable within its budget,
/// the pane shows it is starting until the shell is up, and then it is
/// a live pane, with no failure logged on either side.
#[test]
fn a_shell_slower_than_the_session_budget_still_starts() {
    let mut sb = sandbox();
    let real = marspot_term::test_env::built_binary("marspot-session");
    let delay = BOOT + Duration::from_secs(1);
    trampoline(&mut sb, &format!("sleep {}\nexec '{}' \"$@\"", delay.as_secs(), real.display()));
    let (_, pane, outcome, took) = start(BOOT + SHELL);
    assert!(pane.is_vacant() && !pane.is_exited(), "starting while the spawn runs");
    let outcome = outcome.expect("the spawn lands within its two budgets");
    let spawn = outcome.0.as_ref().unwrap_or_else(|e| panic!("{e}\n{}", log(&sb)));
    sb.own(spawn.child.id() as i32);
    assert!(took >= delay, "landed after the shell started, not at the handshake: {took:?}");
    let log = log(&sb);
    assert!(log.contains("L3_UDS_BOUND") && log.contains("L3_OWNS_PTY"), "{log}");
    for failure in ["session.local.spawn_failed", "core.l3.uds_connect_failed", "core.l3.shell_never_started"] {
        assert!(!log.contains(failure), "{failure}: {log}");
    }
}

/// A trampoline that never says it started: the session fails the
/// shell's start at its deadline, says why to the core, and the pane
/// takes the failed start with that cause.
#[test]
fn a_shell_that_never_starts_is_a_failed_start_with_its_cause() {
    let mut sb = sandbox();
    trampoline(&mut sb, "exec /bin/sleep 300");
    sb.set("MARSPOT_TEST_PTY_DEADLINE_MS", "1500");
    let (sid, pane, outcome, took) = start(BOOT + SHELL);
    let outcome = outcome.expect("the spawn lands");
    let Err(e) = &outcome.0 else { panic!("a failed start\n{}", log(&sb)) };
    assert!(e.contains("the pane's shell did not start") && e.contains("did not say it is a trampoline"), "{e}");
    assert!(took < Duration::from_secs(10), "at the trampoline's deadline, not a budget's: {took:?}");
    let log = log(&sb);
    assert!(log.contains("session.local.spawn_failed"), "{log}");
    assert!(!log.contains("core.l3.uds_connect_failed"), "{log}");
    // the pane takes it as any failed start: a vacant slot no longer starting
    let mut app = app_in(sb.dir(), vec![win(1, vec![pane])]);
    app.adopt_spawn_outcome(sid, outcome);
    let pane = app.panes_mut().find(|p| p.shelld_session_id() == Some(sid)).expect("the pane");
    assert!(pane.is_vacant() && pane.is_exited(), "a failed start");
}
