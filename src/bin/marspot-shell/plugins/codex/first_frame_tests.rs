//! A codex resume's first frame on the fake pane: a codex still drawing
//! at the deadline is up, one that never drew its frame is not, and
//! either way the line that ends the wait says what it saw.

use super::pane::{refresh_op, PaneCodex};
use super::update::Release;
use crate::plugins::pty_op::OpOutcome;
use crate::plugins::pty_op::tests::quiet_tests::first_frame_drive::{run_resume, Frame, Ran};
use std::path::Path;

const SHELL: i32 = 4200;
const CODEX: i32 = 4300;

fn refresh(frame: Frame) -> Ran {
    let pane = PaneCodex {
        sid: 0,
        codex: marspot_proc::ProcId { pid: 4242, start_us: 0 },
        shell_pid: SHELL,
        profile: Some(1),
        argv: None,
    };
    let to = Release::parse("0.164.0").unwrap();
    let op = refresh_op(&pane, Path::new("/Users/x/.codex-profile-1"), "01a133f4-8e7b-7331-9630-9c40ff4b467f", None, to)
        .expect("op builds");
    run_resume(op, CODEX, frame)
}

/// A thread at work when its codex is replaced keeps a spinner going
/// once the new TUI has drawn; past the floor that codex is up.
#[test]
fn a_codex_still_drawing_at_the_deadline_is_drawn_late_not_failed() {
    let ran = refresh(Frame::Late);
    let outcome = ran.outcome.clone().expect("the run ended");
    assert!(matches!(outcome, OpOutcome::DrawnLate { label: "first_frame", .. }), "{outcome:?} {:?}", ran.logs);
    assert!(outcome.is_done(), "a switch's end hook does not end the move");
    let line = ran.line("codex.refresh.drawn_late");
    for want in ["drew=", "floor=2048B", "quiet=", "or_composer=false", "closest=quiet"] {
        assert!(line.contains(want), "{want} missing: {line}");
    }
}

/// Startup noise under the floor is no first frame: still a failure,
/// and the outcome line says how far short it was.
#[test]
fn a_codex_under_the_floor_at_the_deadline_times_out_and_says_why() {
    let ran = refresh(Frame::Short);
    assert!(
        matches!(ran.outcome, Some(OpOutcome::TimedOut { label: "first_frame", .. })),
        "{:?} {:?}",
        ran.outcome,
        ran.logs
    );
    let line = ran.line("codex.refresh.outcome");
    for want in ["drew=600B", "floor=2048B", "or_composer=false", "closest=quiet (1448B short of the floor)"] {
        assert!(line.contains(want), "{want} missing: {line}");
    }
}

/// A codex that paints and stops is done, so the two above can fail.
#[test]
fn a_codex_that_paints_and_stops_is_done() {
    let ran = refresh(Frame::Stops);
    assert_eq!(ran.outcome, Some(OpOutcome::Done), "{:?}", ran.logs);
}

/// A cold restore of pane 0 drawing `frame`.
fn cold_restore(frame: Frame) -> Ran {
    let row = super::cold_record::LastThread {
        sid: 0,
        thread: "01a133f4-8e7b-7331-9630-9c40ff4b467f".into(),
        home: "/Users/x/.codex-profile-2".into(),
        cwd: None,
        model: Some("gpt-5.5".into()),
        shell: marspot_proc::ProcId { pid: SHELL, start_us: 0 },
    };
    let op = super::cold_restore::cold_restore_op(&row, row.model.as_deref(), row.shell).expect("op builds");
    run_resume(op, CODEX, frame)
}

/// A codex slow to start draws nothing for seconds after the line, with
/// the old screen's bytes, well over the floor, already out: the first
/// frame is taken only once the new codex has drawn, and the floor is
/// met by what came after the line alone.
fn waits_for_the_slow_frame(ran: &Ran, tag: &str) {
    let left = ran.left_first_frame_at.unwrap_or_else(|| panic!("never left first_frame: {:?}", ran.logs));
    let drawn = ran.frame_at;
    assert!(drawn.is_some_and(|d| left > d), "first_frame passed at tick {left}, the frame landed at {drawn:?}: {:?}", ran.logs);
    let quiet = ran.logs.iter().find(|l| l.starts_with(&format!("{tag} ")) && l.contains("step=first_frame")).cloned();
    let quiet = quiet.unwrap_or_else(|| panic!("no {tag} line: {:?}", ran.logs));
    assert!(quiet.contains("drew=4250B"), "only the 450 B after the line and the 3800 B frame count: {quiet}");
    assert_eq!(ran.outcome, Some(OpOutcome::Done), "{:?}", ran.logs);
}

#[test]
fn a_refresh_waits_for_a_codex_slow_to_draw_after_a_large_old_screen() {
    waits_for_the_slow_frame(&refresh(Frame::Slow), "codex.refresh.quiet");
}

#[test]
fn a_cold_restore_waits_for_a_codex_slow_to_draw_after_a_large_old_screen() {
    waits_for_the_slow_frame(&cold_restore(Frame::Slow), "codex.cold_restore.quiet");
}

/// A codex restore's card names steps its script has.
#[test]
fn a_codex_restore_carries_a_card_whose_steps_the_script_has() {
    let row = super::cold_record::LastThread {
        sid: 0,
        thread: "01a133f4-8e7b-7331-9630-9c40ff4b467f".into(),
        home: "/Users/x/.codex-profile-2".into(),
        cwd: Some("/w/p".into()),
        model: Some("gpt-5.5".into()),
        shell: marspot_proc::ProcId { pid: SHELL, start_us: 0 },
    };
    let op = super::cold_restore::cold_restore_op(&row, row.model.as_deref(), row.shell).expect("op builds");
    let card = op.card.as_ref().expect("a card");
    assert_eq!((card.agent.as_str(), card.model.as_str()), ("codex", "gpt-5.5"));
    assert!(crate::plugins::pty_op::card::unmapped(&op).is_empty());
}
