//! The lock a run holds over its pane: taken on its first tick, moved
//! along the card's steps, let go when it waits on the person or ends,
//! and never held past its bound.

use std::time::Duration;

use marspot::shell_proto::{BusyEnd, BusyStepKind, BusyVerb, BusyWhy};

use super::super::busy::{self, BusyDecl};
use super::super::tests::{run, setup, step_wall};
use super::super::{EndReason, OpRunner, PaneSession, PtyOp, Step};
use super::*;

/// What the core was told of pane 1, in order, since the last look.
fn told() -> Vec<BusyDecl> {
    busy::take().into_iter().filter(|(sid, _)| *sid == 1).map(|(_, d)| d).collect()
}

fn ends(decls: &[BusyDecl]) -> Vec<BusyEnd> {
    decls.iter().filter_map(|d| if let BusyDecl::Free(f) = d { Some(f.end) } else { None }).collect()
}

fn restore_card() -> Card {
    Card::new(BusyVerb::Restoring)
        .why(BusyWhy::MachineRestarted, "", "")
        .of("claude", Some("claude-fable-5-2[1m]"), Some("/w/p"))
        .step(CardStep::with(BusyStepKind::StartShell, "/w/p", "first"))
        .step(CardStep::new(BusyStepKind::ApplyLaunchArgs, "second"))
        .step(CardStep::with(BusyStepKind::ResumeConversation, "7febb16d", "third"))
}

fn three_steps() -> PtyOp {
    PtyOp::new("test.restore")
        .card(restore_card())
        .step(Step::settle(Duration::from_millis(200)).named("first"))
        .step(Step::settle(Duration::from_millis(200)).named("second"))
        .step(Step::settle(Duration::from_millis(200)).named("third"))
}

#[test]
fn a_run_locks_its_pane_says_each_step_and_unlocks_when_it_is_done() {
    let (state, env, host) = setup();
    let mut r = OpRunner::new(three_steps(), env);
    // the take is per pass of the main loop; look after every tick
    let mut seen = Vec::new();
    for _ in 0..60 {
        run(&mut r, &host, &state, 16);
        seen.extend(told());
    }
    r.on_end(&host, EndReason::PluginRequested);
    seen.extend(told());
    let steps: Vec<u8> = seen.iter().filter_map(|d| if let BusyDecl::Busy(b) = d { Some(b.current) } else { None }).collect();
    assert_eq!(steps, [0, 1, 2], "{seen:?}");
    let BusyDecl::Busy(first) = &seen[0] else { panic!("busy first: {seen:?}") };
    assert_eq!((first.verb, first.why, first.model.as_str(), first.dir.as_str()), (BusyVerb::Restoring, BusyWhy::MachineRestarted, "fable5.2", "/w/p"));
    assert_eq!(first.steps.len(), 3);
    assert!(first.bound_ms as u64 >= stretch_bound(&three_steps(), 0).as_millis() as u64, "the core holds at least as long as the run may");
    assert_eq!(ends(&seen), [BusyEnd::Done], "and it ends unlocked");
}

#[test]
fn a_run_that_does_not_lock_the_keyboard_says_nothing() {
    let (state, env, host) = setup();
    let op = PtyOp::new("cli.send").lock_keys(false).step(Step::settle(Duration::from_millis(50)));
    let mut r = OpRunner::new(op, env);
    run(&mut r, &host, &state, 500);
    r.on_end(&host, EndReason::PluginRequested);
    assert!(told().is_empty());
}

#[test]
fn a_parked_run_lets_go_and_takes_the_lock_again_when_woken() {
    let (state, env, host) = setup();
    let op = PtyOp::new("test.reclaim")
        .step(Step::settle(Duration::from_millis(50)))
        .step(Step::await_user())
        .step(Step::settle(Duration::from_millis(50)));
    let mut r = OpRunner::new(op, env);
    run(&mut r, &host, &state, 300);
    assert!(r.is_awaiting_user());
    let parked = told();
    assert!(matches!(parked.last(), Some(BusyDecl::Free(f)) if f.end == BusyEnd::Done), "parked is not driven: {parked:?}");
    r.on_focus(&host);
    run(&mut r, &host, &state, 32);
    assert!(matches!(told().last(), Some(BusyDecl::Busy(b)) if b.verb == BusyVerb::Working), "woken, it drives the pane again");
}

#[test]
fn a_failed_step_unlocks_naming_the_step_and_why() {
    let (state, env, host) = setup();
    let op = PtyOp::new("test.restore")
        .card(restore_card())
        .step(Step::settle(Duration::from_millis(20)).named("first"))
        .step(Step::settle(Duration::from_millis(20)).named("second"))
        .step(Step::await_shell(42).timeout(Duration::from_millis(100)).named("third"));
    *state.not_shell.lock().unwrap() = true;
    let mut r = OpRunner::new(op, env);
    run(&mut r, &host, &state, 2_000);
    r.on_end(&host, EndReason::PluginRequested);
    let last = told().pop();
    let Some(BusyDecl::Free(f)) = last else { panic!("freed last: {last:?}") };
    assert_eq!((f.end, f.step, f.detail.as_str()), (BusyEnd::Failed, 2, "a job holds the terminal"), "the reason the step gave");
}

#[test]
fn a_closed_pane_unlocks_as_cancelled() {
    let (state, env, host) = setup();
    let mut r = OpRunner::new(three_steps(), env);
    run(&mut r, &host, &state, 50);
    r.on_end(&host, EndReason::PaneClosed);
    assert_eq!(ends(&told()), [BusyEnd::Cancelled]);
}

#[test]
fn a_step_with_no_deadline_cannot_hold_the_pane_past_the_bound() {
    let (state, env, host) = setup();
    let endless = Step { timeout: None, ..Step::await_process(42, |_| false) };
    let op = PtyOp::new("test.endless").step(endless);
    assert_eq!(stretch_bound(&op, 0), Duration::from_secs(70));
    let mut r = OpRunner::new(op, env);
    run(&mut r, &host, &state, 75_000);
    r.on_end(&host, EndReason::PluginRequested);
    assert_eq!(ends(&told()), [BusyEnd::OverBound], "the run ended itself at its bound");
}

#[test]
fn a_stretch_bound_counts_each_steps_deadline_and_the_late_grace() {
    let op = PtyOp::new("t")
        .step(Step::settle(Duration::from_secs(2)))
        .step(Step::await_tui_ready().or_late())
        .step(Step::await_user())
        .step(Step::settle(Duration::from_secs(100)));
    assert_eq!(stretch_bound(&op, 0), Duration::from_secs(2 + 3 * 10 + 10), "up to the wait on the person");
    assert_eq!(stretch_bound(&op, 3), Duration::from_secs(110), "the stretch after it");
}

#[test]
fn a_model_id_is_shortened_for_the_card() {
    assert_eq!(short_model("claude-fable-5-2[1m]"), "fable5.2");
    assert_eq!(short_model("claude-opus-4-8"), "opus4.8");
    assert_eq!(short_model("claude-haiku-4-5-20251001"), "haiku4.5");
    assert_eq!(short_model("claude-sonnet"), "sonnet");
    assert_eq!(short_model("gpt-5.1-codex"), "gpt-5.1-codex");
}

#[test]
fn a_card_step_done_before_the_run_is_ticked_and_the_first_of_the_run_is_running() {
    let (state, env, host) = setup();
    let card = Card::new(BusyVerb::SwitchingAccount)
        .step(CardStep::new(BusyStepKind::NoticeSent, ""))
        .step(CardStep::with(BusyStepKind::QuitAgent, "claude", "first"))
        .step(CardStep::with(BusyStepKind::StartOn, "P2", "third"));
    let op = PtyOp::new("t")
        .card(card)
        .step(Step::settle(Duration::from_millis(100)).named("first"))
        .step(Step::settle(Duration::from_millis(100)).named("second"))
        .step(Step::settle(Duration::from_millis(100)).named("third"));
    let mut r = OpRunner::new(op, env);
    let mut seen = Vec::new();
    for _ in 0..30 {
        run(&mut r, &host, &state, 16);
        seen.extend(told().into_iter().filter_map(|d| if let BusyDecl::Busy(b) = d { Some(b.current) } else { None }));
    }
    assert_eq!(seen, [1, 2], "the second run step is still the first card step's");
}

#[test]
fn a_sleep_or_a_wall_clock_set_back_neither_ends_the_run_nor_lengthens_its_lock() {
    let (state, env, host) = setup();
    let endless = Step { timeout: None, ..Step::await_process(42, |_| false) };
    let mut r = OpRunner::new(PtyOp::new("test.asleep").step(endless.clone()), env);
    run(&mut r, &host, &state, 1_000);
    // an hour asleep: the wall clock jumps, the monotonic one does not
    step_wall(&state, 3_600_000);
    run(&mut r, &host, &state, 1_000);
    assert!(r.finished.is_none(), "waking did not end the run");
    run(&mut r, &host, &state, 70_000);
    r.on_end(&host, EndReason::PluginRequested);
    assert_eq!(ends(&told()), [BusyEnd::OverBound], "it ended at its bound, counted while awake");

    let (state, env, host) = setup();
    step_wall(&state, 7_200_000);
    let mut r = OpRunner::new(PtyOp::new("test.set_back").step(endless), env);
    run(&mut r, &host, &state, 1_000);
    let started = told().iter().find_map(|d| if let BusyDecl::Busy(b) = d { Some(b.started_ms) } else { None });
    assert!(started.is_some_and(|s| s >= 7_200_000), "the card's start is the wall clock's: {started:?}");
    step_wall(&state, -3_600_000);
    run(&mut r, &host, &state, 70_000);
    r.on_end(&host, EndReason::PluginRequested);
    assert_eq!(ends(&told()), [BusyEnd::OverBound], "a wall clock set back an hour kept it no longer");
}
