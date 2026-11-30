//! A whole resume script run on the fake pane, for the plugins whose
//! scripts end in a first-frame wait: the shell takes the line, the
//! program comes up, and its first frame either keeps drawing, paints
//! and stops, or never reaches the floor.

use super::*;

/// What the program draws once it is up.
#[derive(Clone, Copy, PartialEq)]
pub(in crate::plugins) enum Frame {
    /// Repaints at 400 bytes a frame past every deadline.
    Late,
    /// Paints 40 KB and goes still.
    Stops,
    /// 600 bytes of startup noise, then nothing.
    Short,
    /// The old program's screen, 5000 bytes, already out before the
    /// line; once the line is typed, 450 bytes of echo and startup
    /// noise, [`SLOW_START`] of silence while it loads, then a
    /// 3800-byte frame.
    Slow,
}

/// How long a [`Frame::Slow`] program is silent before its frame.
pub(in crate::plugins) const SLOW_START: Duration = Duration::from_secs(5);

pub(in crate::plugins) struct Ran {
    pub outcome: Option<OpOutcome>,
    pub logs: Vec<String>,
    /// Ticks from the start at which the frame landed and at which the
    /// run left the `first_frame` step.
    pub frame_at: Option<usize>,
    pub left_first_frame_at: Option<usize>,
}

impl Ran {
    /// The first log line under `tag`, or an empty string.
    pub fn line(&self, tag: &str) -> String {
        self.logs.iter().find(|l| l.starts_with(&format!("{tag} "))).cloned().unwrap_or_default()
    }
}

/// Run `op` to its end: a parked run is woken, the shell's prompt comes
/// back after the interrupt, and once the line named `resume` is sent
/// `program` runs under the shell and draws `frame` during the step
/// named `first_frame`.
pub(in crate::plugins) fn run_resume(op: PtyOp, program: i32, frame: Frame) -> Ran {
    let resume = op.index_of("resume").expect("the script types a resume line");
    let first_frame = op.index_of("first_frame").expect("the script waits for a first frame");
    let (state, env, host) = setup();
    if frame == Frame::Slow {
        *state.out_len.lock().unwrap() = 5000;
    }
    let mut r = OpRunner::new(op, env);
    let mut drawn = 0u64;
    let (mut since_line, mut frame_at, mut left_first_frame_at) = (0u64, None, None);
    let slow_ticks = SLOW_START.as_millis() as u64 / 16;
    for tick in 0..(120_000 / 16) {
        if *host.ended.lock().unwrap() {
            break;
        }
        r.wake(&host, "focus");
        if r.at > resume && !state.present.lock().unwrap().contains(&program) {
            state.present.lock().unwrap().push(program);
            state.alive.lock().unwrap().push(program);
        }
        // the slow program keeps its own clock from the line, whatever
        // step the run is on
        if r.at > resume {
            since_line += 1;
        }
        let grow = match (r.op.steps.get(r.at).map_or("", |s| s.label), frame) {
            ("fresh_prompt", _) if drawn == 0 => 40,
            (_, Frame::Slow) if since_line == 1 => 450,
            (_, Frame::Slow) if since_line == slow_ticks => {
                frame_at = Some(tick);
                3800
            }
            (_, Frame::Slow) => 0,
            ("first_frame", Frame::Late) => 400,
            ("first_frame", Frame::Stops) if drawn < 40_000 => 400,
            ("first_frame", Frame::Short) if drawn < 600 => 600,
            _ => 0,
        };
        drawn += grow;
        *state.out_len.lock().unwrap() += grow;
        r.on_tick(&host);
        if r.at > first_frame && left_first_frame_at.is_none() {
            left_first_frame_at = Some(tick);
        }
        advance(&state, 16);
    }
    let logs = host.logs.lock().unwrap().clone();
    Ran { outcome: r.finished.clone(), logs, frame_at, left_first_frame_at }
}
