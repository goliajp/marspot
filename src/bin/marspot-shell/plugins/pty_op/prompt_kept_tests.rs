//! The wait for the shell's new prompt after the interrupt, when the
//! interrupt draws nothing at all: pane 430 on 2026-12-10.
//!
//! claude caught SIGTERM and exited 143 with the terminal still raw,
//! zsh drew its prompt, and the Ctrl-C before the resume line drew
//! `drew=0B floor=0B quiet=5002ms/300ms`: the switch timed out at
//! `fresh_prompt` with claude already gone.

use std::sync::{Arc, Mutex};

use super::super::tests::{run, setup};
use super::super::{OpOutcome, OpRunner, PtyOp};
use crate::plugins::{EndReason, PaneSession};

/// What the pane's output ended with before the interrupt: claude's
/// teardown, its resume hint, and zsh's prompt (from the session's
/// byte log, user and host names replaced).
const BEFORE: &[u8] = b"\x1b[?1006l\x1b[?1003l\x1b[?1002l\x1b[?1000l\x1b[?25h\x1b[?1004l\x1b[<u\x1b[?1049l\x1b[>4m\
\x1b[?2031l\x1b[?2004l\x1b(B\x0f\x1b[0m\x1b[?1016l\x1b[?7h\x1b[?25h\x1b7\x1b[r\x1b8\x1b]0;\x07\x1b[2m\x1b[22m\r\n\
\x1b[2mResume this session with:\x1b[22m\r\n\x1b[2mclaude --resume 384eb23e-e363-4802-988a-5db7a8fea3d9\x1b[22m\r\n\
\x1b[2m\x1b[22m\x1b]2;me@host:~/spg\x07\x1b]133;D;143\x07\r\x1b[0m\x1b[27m\x1b[24m\x1b[J\x1b]133;A\x07\
\x1b[01;31m\xe2\x9e\x9c  \x1b[36mspg\x1b[00m \x1b[01;34mgit:(\x1b[31mdevelop\x1b[34m)\x1b[00m \x1b]133;B\x07\x1b[K\x1b[?1h\x1b=\x1b[?2004h";

const SHELL: i32 = 956;

struct Ran {
    sent: Vec<Vec<u8>>,
    outcome: Option<OpOutcome>,
    logs: Vec<String>,
}

/// The switch's line typed at a shell whose interrupt draws nothing,
/// with `isig` as the terminal reports it, for `ms` of the run's clock.
fn typed_at_silent_shell(isig: Option<bool>, ms: u64) -> Ran {
    let (state, env, host) = setup();
    *state.out_len.lock().unwrap() = BEFORE.len() as u64;
    *state.isig.lock().unwrap() = isig;
    let outcome = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&outcome);
    let op = PtyOp::new("cc.profile_cycle").shell_line(SHELL, b"claude --resume 384eb23e\r".to_vec(), "resume");
    let mut r = OpRunner::new(op, env).on_finish(move |_, o| *sink.lock().unwrap() = Some(o.clone()));
    run(&mut r, &host, &state, ms);
    r.on_end(&host, EndReason::PluginRequested);
    let outcome = outcome.lock().unwrap().clone();
    Ran { sent: state.sent.lock().unwrap().clone(), outcome, logs: host.logs.lock().unwrap().clone() }
}

/// `ISIG` off: the interrupt was a key, the prompt on screen is the one
/// to type at; the line is killed and typed once the pane has been still.
#[test]
fn a_prompt_already_drawn_counts_when_the_interrupt_was_a_key() {
    let ran = typed_at_silent_shell(Some(false), 2_000);
    assert_eq!(ran.sent, vec![b"\x03".to_vec(), b"\x15".to_vec(), b"claude --resume 384eb23e\r".to_vec()], "{:?}", ran.logs);
    assert_eq!(ran.outcome, Some(OpOutcome::Done), "{:?}", ran.logs);
    let kept = ran.logs.iter().find(|l| l.starts_with("cc.profile_cycle.prompt_kept")).expect("said why");
    assert!(kept.contains("step=fresh_prompt") && kept.contains("ISIG off"), "{kept}");
}

/// `ISIG` on, or unreadable: the signal may still come and abandon a
/// line typed now, so the wait runs out as it did on the pane.
#[test]
fn a_silent_interrupt_with_signals_on_still_times_out() {
    for isig in [Some(true), None] {
        let ran = typed_at_silent_shell(isig, 6_000);
        assert_eq!(ran.sent, vec![b"\x03".to_vec()], "{isig:?}: nothing typed after the interrupt");
        assert!(
            matches!(ran.outcome, Some(OpOutcome::TimedOut { label: "fresh_prompt", .. })),
            "{isig:?}: {:?}",
            ran.outcome
        );
        assert!(ran.logs.iter().any(|l| l.contains("drew=0B floor=0B")), "{isig:?}: {:?}", ran.logs);
    }
}
