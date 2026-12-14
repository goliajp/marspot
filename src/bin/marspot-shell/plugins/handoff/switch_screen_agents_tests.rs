//! Each agent's first screen, as recorded, read by the reader the guard
//! before the paste uses: every agent at its input box passes it, and a
//! question each asks on starting stops it.  Then whole handoffs to each
//! agent over its recorded screen, a question that comes up after the
//! paste stopping the Enter, and the note a question after long output
//! leaves.

use marspot::shell_proto::BusyEnd;

use super::screen_tests::World;
use super::*;
use crate::plugins::pty_op::OpOutcome;
use crate::plugins::pty_op::box_up;
use crate::plugins::pty_op::tests::quiet_tests::dialog_drive::{Question, Then};

/// Codex 0.177 resuming a conversation on pane 481 (72 by 74), from the
/// line to the screen the handover was pasted into; every letter and
/// digit of the conversation and the paths is blanked out.
const CODEX_RESUME: (&[u8], u16, u16) = (include_bytes!("fixtures/codex-resume-box.raw"), 72, 74);
/// The fixtures below were recorded on a 77 by 40 terminal, each agent
/// started as the handoff starts it, on a new conversation, up to its
/// first input box, paths and names blanked out.
const CODEX_NEW: (&[u8], u16, u16) = (include_bytes!("fixtures/codex-new-box.raw"), 77, 40);
/// Gemini CLI 0.73: a box shaded by half blocks, no rules, a `>` prompt.
const GEMINI: (&[u8], u16, u16) = (include_bytes!("fixtures/gemini-box.raw"), 77, 40);
/// Kimi Code 2.10.
const KIMI: (&[u8], u16, u16) = (include_bytes!("fixtures/kimi-box.raw"), 77, 40);
/// Claude 2.1.346 without its full-screen mode: drawn in the scrollback.
const CLAUDE_INLINE: (&[u8], u16, u16) = (include_bytes!("fixtures/claude-inline-box.raw"), 77, 40);
/// Claude 2.1.346 full screen, as pane 488 drew it.
const CLAUDE_FULL: (&[u8], u16, u16) = (include_bytes!("fixtures/claude-input-box.raw"), 77, 74);
/// Gemini CLI asking whether to trust the folder, its cursor left under
/// the question.
const GEMINI_TRUST: (&[u8], u16, u16) = (include_bytes!("fixtures/gemini-trust.raw"), 77, 40);
/// Kimi Code 2.9 asking whether to trust the project, between rules, the
/// cursor hidden on its choice.
const KIMI_TRUST: (&[u8], u16, u16) = (include_bytes!("fixtures/kimi-trust.raw"), 77, 40);

fn at_box((bytes, cols, rows): (&[u8], u16, u16)) -> bool {
    box_up(bytes, cols, rows)
}

#[test]
fn handoff_screen_every_agent_at_its_input_box_is_read_as_there() {
    for (name, f) in [
        ("codex resuming", CODEX_RESUME),
        ("codex", CODEX_NEW),
        ("gemini", GEMINI),
        ("kimi", KIMI),
        ("claude inline", CLAUDE_INLINE),
        ("claude full screen", CLAUDE_FULL),
    ] {
        assert!(
            at_box(f),
            "{name}:\n{}",
            crate::plugins::pty_op::screen_of(f.0, f.1, f.2)
        );
    }
}

#[test]
fn handoff_screen_a_question_on_starting_is_not_an_input_box() {
    for (name, f) in [("gemini trust", GEMINI_TRUST), ("kimi trust", KIMI_TRUST)] {
        assert!(
            !at_box(f),
            "{name}:\n{}",
            crate::plugins::pty_op::screen_of(f.0, f.1, f.2)
        );
    }
}

/// A handoff to `to` over its recorded first screen pastes the handover
/// and enters it.
#[test]
fn handoff_screen_a_handoff_types_into_every_agent_at_its_input_box() {
    for (to, f) in [
        (Agent::Codex, CODEX_RESUME),
        (Agent::Codex, CODEX_NEW),
        (Agent::Gemini, GEMINI),
        (Agent::Kimi, KIMI),
        (Agent::Claude, CLAUDE_INLINE),
        (Agent::Claude, CLAUDE_FULL),
    ] {
        let w = World::new(&format!("shows-{}-{}", to.key(), f.0.len()));
        let ran = w.run(to, Vec::new, Then::Shows(f.0, f.1, f.2));
        assert_eq!(ran.outcome, Some(OpOutcome::Done), "{to:?}: {:?}", ran.logs);
        assert_eq!(ran.pastes.len(), 1, "{to:?}: {:?}", ran.logs);
        assert!(ran.pastes[0].1.starts_with(transcript::MARKER));
        assert_eq!(
            ran.keys.last().map(Vec::as_slice),
            Some(&b"\r"[..]),
            "{to:?}: entered"
        );
        assert_eq!(
            ran.logs
                .iter()
                .filter(|l| l.contains("the input box is up"))
                .count(),
            2,
            "{to:?}: {:?}",
            ran.logs
        );
        drop(w.state);
    }
}

/// A handoff whose agent puts a question up once the handover is
/// pasted: the guard before the Enter stops the run, nothing is
/// entered, and the pane is unlocked with a note.
#[test]
fn handoff_screen_a_question_after_the_paste_gets_no_enter() {
    for to in [Agent::Claude, Agent::Codex] {
        let w = World::new(&format!("on-paste-{}", to.key()));
        let ran = w.run(to, Vec::new, Then::AsksOnPaste);
        let Some(OpOutcome::Failed { label, err, .. }) = &ran.outcome else {
            panic!("{to:?}: {:?} {:?}", ran.outcome, ran.logs)
        };
        assert_eq!(*label, "box_before_submit", "{to:?}: {:?}", ran.logs);
        assert_eq!(
            ran.pastes.len(),
            1,
            "{to:?}: the handover went in before the question"
        );
        assert!(
            !ran.keys.contains(&b"\r".to_vec()),
            "{to:?}: {:?}",
            ran.keys
        );
        assert!(!ran.refused, "no Enter reached the question");
        assert!(
            err.contains("it shows no input box") && err.contains("the handover was not typed"),
            "{err}"
        );
        assert_eq!(
            ran.freed.as_ref().map(|f| (f.end, f.detail.as_str())),
            Some((BusyEnd::Failed, err.as_str()))
        );
        drop(w.state);
    }
}

/// A question drawn after more output since the line than a held
/// screen is rebuilt from for the dialog answerer: the note still names
/// what the screen shows, read from the same output the guard read.
#[test]
fn handoff_screen_a_question_after_long_output_is_named_in_the_note() {
    let w = World::new("long");
    let long = || Question {
        bytes: 70 * 1024,
        ..Question::plain(
            "A newer build is ready\n\n Restart now to use it?",
            &["Restart now", "Later"],
            1,
            0,
        )
    };
    let ran = w.run(Agent::Codex, move || vec![long()], Then::Settles);
    let Some(OpOutcome::Failed { label, err, .. }) = &ran.outcome else {
        panic!("{:?} {:?}", ran.outcome, ran.logs)
    };
    assert_eq!(*label, "box_before_paste", "{:?}", ran.logs);
    assert!(err.contains("it shows no input box"), "{err}");
    assert!(!err.contains("could not be read"), "{err}");
    drop(w.state);
}
