//! Past the floor, a status line ticking counts as still; a held
//! pane's input box is looked for in what its new program drew, not
//! in the picture held from before the run.

use super::*;

/// Ticks the runner while the pane writes `bytes` every `every_ms`.
fn run_writing(r: &mut OpRunner, host: &Host, state: &FakeState, ms: u64, bytes: u64, every_ms: u64) {
    for i in 0..(ms / 16) {
        if *host.ended.lock().unwrap() {
            return;
        }
        if (i * 16) % every_ms < 16 {
            *state.out_len.lock().unwrap() += bytes;
        }
        r.on_tick(host);
        advance(state, 16);
    }
}

/// The cycle's first frame: held, a floor, the box, a late deadline.
fn cycle_first_frame() -> PtyOp {
    PtyOp::new("test.cycle").hold_screen(true).step(
        Step::await_quiet(Duration::from_millis(1_500))
            .after_bytes(2048)
            .or_composer()
            .or_drawn_late()
            .timeout(Duration::from_secs(8))
            .named("first_frame"),
    )
}

/// Pane 482, 2026-11-28: a resumed claude drew 40 KB, then went to
/// work on the resume sentence and redrew its elapsed time, about 35
/// bytes a second, for the whole 30 s. The quiet timer never ran out
/// and no box was recognised.
#[test]
fn a_status_line_ticking_past_the_floor_is_quiet_within_two_seconds() {
    let (state, env, host) = setup();
    *state.replayed.lock().unwrap() = Some("✻ Working… (3s)".into());
    let mut r = OpRunner::new(cycle_first_frame(), env);
    run(&mut r, &host, &state, 50);
    *state.out_len.lock().unwrap() += 40_000;
    run_writing(&mut r, &host, &state, 1_400, 35, 1_000);
    assert!(!*host.ended.lock().unwrap(), "the window has not passed since the paint");
    run_writing(&mut r, &host, &state, 1_100, 35, 1_000);
    assert_eq!(r.finished, Some(OpOutcome::Done));
    let logs = host.logs.lock().unwrap();
    assert!(logs.iter().any(|l| l.starts_with("test.cycle.quiet") && l.contains("a status line ticking")), "{logs:?}");
}

/// A small write is a tick only once the pane has paused after it: the
/// clear-screen that opens a repaint is small too.
#[test]
fn the_first_small_write_of_a_repaint_is_not_a_tick() {
    let (state, env, host) = setup();
    let mut r = OpRunner::new(cycle_first_frame(), env);
    run(&mut r, &host, &state, 50);
    *state.out_len.lock().unwrap() += 40_000;
    run(&mut r, &host, &state, 400);
    *state.out_len.lock().unwrap() += 10;
    run(&mut r, &host, &state, 900);
    // the next tick takes a sample, with one older than the window
    let last = r.samples.back().expect("sampled since the paint").0;
    while r.env.now().duration_since(last).unwrap() < quiet::SAMPLE_EVERY {
        r.on_tick(&host);
        advance(&state, 16);
    }
    assert!(r.grown_over(Duration::from_millis(1_500), 0).is_some(), "the window is covered");
    *state.out_len.lock().unwrap() += 30;
    r.on_tick(&host);
    assert!(!*host.ended.lock().unwrap(), "30 B just written, a repaint may follow");
    *state.out_len.lock().unwrap() += 20_000;
    advance(&state, 16);
    run(&mut r, &host, &state, 2_000);
    assert_eq!(r.finished, Some(OpOutcome::Done));
    let logs = host.logs.lock().unwrap();
    assert!(!logs.iter().any(|l| l.contains("a status line ticking")), "{logs:?}");
}

/// More than a status line over the window is a program still drawing:
/// it runs out as before, late and typing nothing.
#[test]
fn output_over_the_status_line_allowance_past_the_floor_is_not_quiet() {
    let (state, env, host) = setup();
    *state.replayed.lock().unwrap() = Some("✻ Working…".into());
    let mut r = OpRunner::new(cycle_first_frame(), env);
    run(&mut r, &host, &state, 50);
    *state.out_len.lock().unwrap() += 40_000;
    run_writing(&mut r, &host, &state, 6_000, 400, 500);
    assert!(!*host.ended.lock().unwrap(), "1.2 KB per window keeps it drawing");
    run_writing(&mut r, &host, &state, 3_000, 400, 500);
    assert!(matches!(r.finished, Some(OpOutcome::DrawnLate { .. })), "{:?}", r.finished);
    let late = host.logs.lock().unwrap().iter().find(|l| l.starts_with("test.cycle.drawn_late")).cloned();
    assert!(late.as_deref().is_some_and(|l| l.contains("over the status-line allowance")), "{late:?}");
}

/// A wait without a floor keeps waiting for silence.
#[test]
fn a_wait_without_a_floor_does_not_take_a_tick_for_quiet() {
    let (state, env, host) = setup();
    let op = PtyOp::new("test.wait").step(Step::await_quiet(Duration::from_millis(1_500)));
    let mut r = OpRunner::new(op, env);
    *state.out_len.lock().unwrap() += 40_000;
    run_writing(&mut r, &host, &state, 5_000, 35, 1_000);
    assert!(!*host.ended.lock().unwrap());
}

/// A switch holds the leaving agent's picture, input box and all, while
/// the new one starts underneath. That box is not the new agent's.
#[test]
fn a_held_pane_is_judged_by_what_its_new_program_drew() {
    let (state, env, host) = setup();
    *state.screen.lock().unwrap() = CLAUDE_BOX.into();
    *state.replayed.lock().unwrap() = Some("$ claude --resume x\n✳ Starting…".into());
    let op = PtyOp::new("test.cycle").hold_screen(true).step(
        Step::await_quiet(Duration::from_millis(1_500)).after_bytes(2048).or_composer(),
    );
    let mut r = OpRunner::new(op, env);
    run(&mut r, &host, &state, 50);
    *state.out_len.lock().unwrap() += 600;
    run_spinning(&mut r, &host, &state, 4_000);
    assert!(!*host.ended.lock().unwrap(), "the held box belongs to the agent that left");
    *state.replayed.lock().unwrap() = Some(CLAUDE_BOX.into());
    run_spinning(&mut r, &host, &state, 1_000);
    assert_eq!(r.finished, Some(OpOutcome::Done));
}

/// Claude at work under its input box, as the bytes arrive: the status
/// line above the rule is redrawn in place each second.
#[test]
fn claudes_busy_screen_rebuilt_from_its_bytes_shows_the_input_box() {
    let rule = format!("\x1b[2m{}\x1b[22m", "─".repeat(80));
    let mut bytes = format!(
        "\x1b[H\x1b[2J⏺ Read 3 files\r\n\r\n\x1b[38;5;174m✻\x1b[39m Working… \x1b[2m(12s · esc to interrupt)\x1b[22m\r\n\r\n\
         {rule}\r\n❯\u{a0}\r\n{rule}\r\n  \x1b[2m? for shortcuts\x1b[22m"
    );
    // one tick of the elapsed time
    let tick = "\x1b[5A\r\x1b[2K\x1b[38;5;174m✻\x1b[39m Working… \x1b[2m(13s · esc to interrupt)\x1b[22m\x1b[5B\r";
    assert!((tick.len() as u64) <= quiet::STATUS_TICK_BYTES);
    bytes.push_str(tick);
    let screen = crate::plugins::pty_op::real_env::screen_of(bytes.as_bytes(), 80, 24);
    assert!(screen.contains("(13s · esc to interrupt)"), "{screen}");
    assert!(composer_on_screen(&screen), "{screen}");
}

#[test]
fn the_nearer_condition_is_named() {
    let base = quiet::Missed {
        drawn: 400_000,
        floor: 2048,
        quiet: Duration::from_millis(100),
        still: Duration::from_millis(1_500),
        grew: Some(40_000),
        boxed: Some(true),
        or_composer: true,
    };
    let text = base.to_string();
    assert!(text.contains("closest=composer (33856B over the trickle allowance)"), "{text}");
    let unboxed = quiet::Missed { drawn: 600, grew: Some(1_000), boxed: Some(false), ..base }.to_string();
    assert!(unboxed.contains("closest=composer (no input box on screen)"), "{unboxed}");
    let short = quiet::Missed { drawn: 600, grew: None, boxed: Some(false), ..base }.to_string();
    assert!(short.contains("closest=quiet (1448B short of the floor)"), "{short}");
    let plain = quiet::Missed { or_composer: false, ..base }.to_string();
    assert!(plain.contains("closest=quiet (1400ms short of still, 39744B over the status-line allowance)"), "{plain}");
    let ticking = quiet::Missed { or_composer: false, grew: Some(35), ..base }.to_string();
    assert!(ticking.contains("closest=quiet (1400ms short of still)"), "{ticking}");
}
