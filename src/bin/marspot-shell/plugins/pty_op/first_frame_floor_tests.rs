//! A first frame counts from the line that started the program,
//! not from the step that waits for it.

use super::*;

/// A program quicker than the tick still counts as having drawn.
///
/// The readiness probe reads the bytes a line produced, and it used
/// to start reading when it first ran -- so a program that took the
/// terminal in the gap between the send and that first tick wrote
/// its declaration into a window nobody was looking at. The step
/// then waited its whole budget and reported a pane that drew
/// nothing, while the pane was showing a full screen. Measured end
/// to end on 2026-10-01: painted at :31, the step opened at :32,
/// gave up thirty seconds later.
#[test]
fn a_program_that_drew_before_the_step_opened_still_counts() {
    let (state, env, host) = setup();
    let mut r = OpRunner::new(
        PtyOp::new("test.quick")
            .step(Step::send(b"claude\r".to_vec()).named("resume"))
            .step(Step::await_tui_ready().timeout(Duration::from_millis(500))),
        env,
    );
    // The send goes out and the readiness step opens on an empty
    // stream. The program then takes the terminal and goes quiet,
    // which under the old rule was a declaration written into a
    // window nobody was reading.
    // Exactly one tick, so the send is out and the readiness step
    // has not opened yet. The bytes arrive in that gap -- which is
    // the whole case: under the old rule the step then started
    // reading from after them and saw an empty stream forever.
    run(&mut r, &host, &state, 16);
    *state.tail.lock().unwrap() = b"\x1b[?1049h\x1b[?2004h".to_vec();
    *state.out_len.lock().unwrap() = 20;
    run(&mut r, &host, &state, 300);
    assert!(
        *host.ended.lock().unwrap(),
        "what the line produced is the evidence, whenever it arrived"
    );
}

/// The same gap, one step later: the floor on bytes drawn counts
/// what the line produced, not what arrived after the step opened.
///
/// A program that paints its first screen and then waits is
/// finished before a later step gets a turn, and that step's own
/// reckoning says nothing was drawn -- so a floor of two kilobytes
/// can never be reached and the run gives up on a pane that is
/// showing a full screen. Measured end to end: 4604 bytes in, and
/// the step that wanted 2048 of them timed out after thirty
/// seconds.
#[test]
fn a_first_frame_painted_before_the_step_opened_counts_too() {
    let (state, env, host) = setup();
    let mut r = OpRunner::new(
        PtyOp::new("test.painted")
            .step(Step::send(b"claude\r".to_vec()).named("resume"))
            // The step in between is the one that consumes the
            // paint: it is satisfied by the same bytes, and the
            // frame wait then opens on the far side of them.
            .step(Step::await_tui_ready().timeout(Duration::from_millis(400)))
            .step(
                Step::await_quiet(Duration::from_millis(50))
                    .after_bytes(2048)
                    .timeout(Duration::from_millis(600)),
            ),
        env,
    );
    run(&mut r, &host, &state, 16);
    // The whole screen, at once.
    *state.tail.lock().unwrap() = b"\x1b[?1049h\x1b[?2004h".to_vec();
    *state.out_len.lock().unwrap() = 4604;
    run(&mut r, &host, &state, 500);
    assert!(
        *host.ended.lock().unwrap(),
        "the floor is about what the line produced, not about when this step woke up"
    );
}

/// And a floor that is genuinely not reached still holds.
#[test]
fn a_program_that_barely_painted_does_not_pass_the_floor() {
    let (state, env, host) = setup();
    let mut r = OpRunner::new(
        PtyOp::new("test.thin")
            .step(Step::send(b"claude\r".to_vec()).named("resume"))
            .step(
                Step::await_quiet(Duration::from_millis(50))
                    .after_bytes(2048)
                    .timeout(Duration::from_millis(300)),
            ),
        env,
    );
    run(&mut r, &host, &state, 16);
    *state.out_len.lock().unwrap() = 12;
    run(&mut r, &host, &state, 400);
    assert!(
        matches!(r.finished, Some(OpOutcome::TimedOut { .. })),
        "twelve bytes is not a first frame: {:?}",
        r.finished
    );
}

/// And a frame that never moves does not stop it.
#[test]
fn a_held_screen_does_not_starve_the_wait() {
    let (state, env, host) = setup();
    // `pane_modes` pinned: this is what a hold looks like from the
    // shm side — the same frame, forever.
    *state.modes.lock().unwrap() = Some((7, 0x25));
    let mut r = OpRunner::new(
        PtyOp::new("test.held")
            .step(Step::await_tui_ready().timeout(Duration::from_millis(500))),
        env,
    );
    // Nothing written yet when the step opens; the program writes
    // afterwards, which is the only thing that still moves under a
    // hold.
    run(&mut r, &host, &state, 32);
    *state.tail.lock().unwrap() = b"\x1b[?1049h\x1b[?2004h".to_vec();
    *state.out_len.lock().unwrap() = 20;
    run(&mut r, &host, &state, 300);
    assert!(
        *host.ended.lock().unwrap(),
        "the wait must not depend on a frame the hold is preventing"
    );
}
