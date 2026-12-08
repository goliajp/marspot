//! A line the shell would refuse is refused before the program in front
//! is taken down; an accepted one goes on as before.  Also the checks
//! each restart path's own tests run its script through.

use std::sync::{Arc, Mutex};

use super::super::tests::{run, setup};
use super::super::{OpOutcome, OpRunner, PtyOp, Step, StepKind};
use crate::plugins::{EndReason, PaneSession};
use marspot_proc::ProcId;

const HELD: &str = "pid 99 (vim) holds the terminal, not the shell; ending pid 42 would not give the shell its terminal";

fn id(pid: i32) -> ProcId {
    ProcId { pid, start_us: 0 }
}

/// What a run did, as the fake world saw it.
pub(in crate::plugins) struct Ran {
    pub(in crate::plugins) signals: Vec<(i32, i32)>,
    pub(in crate::plugins) sent: Vec<String>,
    pub(in crate::plugins) alive: Vec<i32>,
    pub(in crate::plugins) outcome: Option<OpOutcome>,
    pub(in crate::plugins) logs: Vec<String>,
}

/// Run `op` with `target` alive and, when `refused`, another program
/// holding the shell's terminal; for `ms` of its clock.
pub(in crate::plugins) fn run_with(op: PtyOp, target: i32, refused: bool, ms: u64) -> Ran {
    let (state, env, host) = setup();
    state.alive.lock().unwrap().push(target);
    *state.held_by_another.lock().unwrap() = refused.then(|| HELD.to_string());
    let outcome = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&outcome);
    let mut r = OpRunner::new(op, env).on_finish(move |_, o| *sink.lock().unwrap() = Some(o.clone()));
    // whatever is typed, the pane draws something back: a shell's new
    // prompt after the interrupt, a program starting after the line
    let mut typed = 0;
    for _ in 0..ms / 16 {
        run(&mut r, &host, &state, 16);
        let n = state.sent.lock().unwrap().len();
        if n > typed {
            typed = n;
            *state.out_len.lock().unwrap() += 4096;
        }
    }
    r.on_end(&host, EndReason::PluginRequested);
    let sent = state.sent.lock().unwrap().iter().map(|b| String::from_utf8_lossy(b).into_owned()).collect();
    Ran {
        signals: state.signals.lock().unwrap().clone(),
        sent,
        alive: state.alive.lock().unwrap().clone(),
        outcome: outcome.lock().unwrap().clone(),
        logs: host.logs.lock().unwrap().clone(),
    }
}

/// `op`, refused at its check: nothing signalled, nothing typed, the
/// program alive, the run failed at the check and saying why.
pub(in crate::plugins) fn assert_refused_before_ending(op: PtyOp, target: i32) {
    let name = op.name;
    let ran = run_with(op, target, true, 60_000);
    assert!(ran.signals.is_empty(), "{name}: nothing is taken down: {:?}", ran.signals);
    assert!(ran.sent.is_empty(), "{name}: nothing is typed: {:?}", ran.sent);
    assert!(ran.alive.contains(&target), "{name}: the program keeps running");
    assert!(
        matches!(&ran.outcome, Some(OpOutcome::Failed { label: "shell_back", err, .. }) if err == HELD),
        "{name}: {:?} {:?}",
        ran.outcome,
        ran.logs
    );
    let said = format!("{name}.not_typed pane 1: {HELD}; pid {target} left running");
    assert!(ran.logs.contains(&said), "{name}: {:?}", ran.logs);
}

/// The check sits right before the first step that takes a program
/// down, for `shell` and the program that step takes down.
pub(in crate::plugins) fn assert_checked_before_ending(op: &PtyOp, shell: i32, target: ProcId) {
    let first = op.steps.iter().position(|s| matches!(s.kind, StepKind::Terminate { .. })).expect("a step takes the program down");
    let labels: Vec<&str> = op.steps.iter().map(|s| s.label).collect();
    assert!(first > 0, "{labels:?}");
    assert!(
        matches!(op.steps[first - 1].kind, StepKind::ShellBack { shell: s, target: t } if s == shell && t == target),
        "{}: {labels:?}",
        op.name
    );
    let checks = op.steps.iter().filter(|s| matches!(s.kind, StepKind::ShellBack { .. })).count();
    assert_eq!(checks, 1, "{labels:?}");
}

fn restart(target: i32) -> PtyOp {
    PtyOp::new("test.restart")
        .step(Step::terminate(id(target), libc::SIGTERM).escalate_after(std::time::Duration::from_secs(3), libc::SIGKILL))
        .shell_line(4200, b"agent --resume x\r".to_vec(), "start")
}

#[test]
fn a_line_the_shell_would_refuse_leaves_the_program_running() {
    let op = restart(42);
    assert_checked_before_ending(&op, 4200, id(42));
    assert_refused_before_ending(op, 42);
}

#[test]
fn an_accepted_line_still_ends_the_program_and_starts_the_next() {
    let ran = run_with(restart(42), 42, false, 20_000);
    assert_eq!(ran.signals, vec![(42, libc::SIGTERM), (42, libc::SIGKILL)]);
    assert_eq!(ran.sent, vec!["\x03".to_string(), "agent --resume x\r".to_string()]);
    assert!(matches!(ran.outcome, Some(OpOutcome::Done)), "{:?}", ran.outcome);
}

/// A run that takes nothing down has nothing to check; one that types
/// two lines at the same shell checks once.
#[test]
fn the_check_goes_only_where_a_program_is_taken_down() {
    let plain = PtyOp::new("t").shell_line(4200, b"ls\r".to_vec(), "ls");
    assert!(!plain.steps.iter().any(|s| matches!(s.kind, StepKind::ShellBack { .. })));
    let twice = restart(42).shell_line(4200, b"ls\r".to_vec(), "ls");
    assert_checked_before_ending(&twice, 4200, id(42));
}
