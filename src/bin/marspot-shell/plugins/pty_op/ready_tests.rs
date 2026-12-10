//! When the program in the pane has taken the terminal.

use super::*;

/// Readiness is the program's own declaration, read off the byte
/// stream rather than off a published frame.
///
/// The frame cannot be the evidence: this step runs inside a
/// script that holds the screen, so nothing is republished and the
/// sequence number never moves.  Every switch on 2026-09-30 sat
/// out its whole budget with both mode flags already set, waiting
/// for a newer frame that a hold guarantees will not come.
#[test]
fn readiness_comes_from_the_bytes_not_the_frame() {
    let (state, env, host) = setup();
    // A shell prompt: bracketed paste on, no alternate screen.
    *state.tail.lock().unwrap() = b"\x1b[?2004h$ ".to_vec();
    *state.out_len.lock().unwrap() = 10;
    let mut r = OpRunner::new(
        PtyOp::new("test.ready")
            .step(Step::await_tui_ready().timeout(Duration::from_millis(500))),
        env,
    );
    run(&mut r, &host, &state, 200);
    assert!(!*host.ended.lock().unwrap(), "a shell is not a full-screen program");

    // The program takes the terminal.
    *state.tail.lock().unwrap() =
        b"\x1b[?2004h$ claude\r\n\x1b[?1049h\x1b[?2004h".to_vec();
    *state.out_len.lock().unwrap() = 40;
    run(&mut r, &host, &state, 400);
    assert!(*host.ended.lock().unwrap(), "both declarations are the answer");
}
