//! [`StepKind::AwaitQuiet`]: when a pane has finished drawing, and
//! what is said when it never does.

use std::time::Duration;

use super::{LogLevel, OpOutcome, OpRunner, PaneSessionHost, Step, StepKind};

mod missed;
pub(super) use missed::Missed;

/// How often a wait with a floor or `or_composer` samples the output
/// counter, and at most how often it looks at the pane's frame.
pub(super) const SAMPLE_EVERY: Duration = Duration::from_millis(500);

/// Output an agent's spinner may produce and still count as still.
/// Measured on a working claude: 1.1-1.9 KB per 1.5 s, with one 5 KB
/// burst; a resumed conversation repainting is tens of KB at a time.
pub(super) const TRICKLE_BYTES_PER_SEC: u64 = 4 * 1024;

/// Output past the floor that still counts as still, over the whole
/// `still` window: a busy agent's status line ticking. Pane 482
/// (2026-11-28) kept the quiet timer from ever running out with 35 B
/// per 1.5 s, an elapsed-time counter redrawn in place for 30 s. One
/// status line rewritten whole is under 256 B at 200 columns with its
/// colours; the spinner animating is 1.1 KB and up over the same
/// window, and any full-screen repaint is kilobytes.
pub(super) const STATUS_TICK_BYTES: u64 = 256;

/// How long the last byte must be past before a status line ticking
/// counts: a 30 B clear-screen right before a 20 KB frame is not one.
/// Samples are this far from a once-a-second tick at least every
/// other time.
const TICK_PAUSE: Duration = Duration::from_millis(SAMPLE_EVERY.as_millis() as u64 / 2);

/// Most output since the line a held pane's screen is rebuilt from to
/// look for an input box: a new conversation's first screen is a few
/// KB.
const HELD_REPLAY_MAX: u64 = 64 * 1024;

/// Samples a wait keeps: enough to span its window.
const SAMPLES_KEPT: usize = 8;

/// Is an agent's input box drawn on this screen?
///
/// Claude Code rules the box off above its prompt line, which is what
/// tells it from the messages already sent: those carry the same glyph
/// but no rule.  Kimi's prompt is a plain `>` under a box's top edge.
pub(in crate::plugins) fn composer_on_screen(screen: &str) -> bool {
    let bare = |l: &str| l.trim().trim_matches(['│', '┃', '|']).trim().to_string();
    let lines: Vec<String> = screen.lines().map(bare).collect();
    lines.windows(2).any(|w| {
        !w[0].is_empty()
            && w[0].chars().all(|c| matches!(c, '─' | '━' | '╭' | '╮'))
            && (w[1].starts_with(['\u{276f}', '\u{203a}']) || (w[0].starts_with('╭') && w[1].starts_with('>')))
    })
}

/// Steps that write to the pane. Once a first frame has run out on a
/// program that is still drawing, these are the ones left out: text
/// typed into a program mid-redraw can land as half a line.
fn types_into_pane(kind: &StepKind) -> bool {
    matches!(
        kind,
        StepKind::Send(_)
            | StepKind::SendJob { .. }
            | StepKind::Paste(_)
            | StepKind::PasteJob(_)
            | StepKind::RestoreComposer(_)
            | StepKind::Submit { .. }
    )
}

impl Step {
    /// Require this much output before the quiet counts — see
    /// [`StepKind::AwaitQuiet`].
    pub fn after_bytes(mut self, n: u64) -> Self {
        if let StepKind::AwaitQuiet { min_bytes, .. } = &mut self.kind {
            *min_bytes = n;
        }
        self
    }
    /// Also finish when an agent's input box is on screen — see
    /// [`StepKind::AwaitQuiet`].
    pub fn or_composer(mut self) -> Self {
        if let StepKind::AwaitQuiet { or_composer, .. } = &mut self.kind {
            *or_composer = true;
        }
        self
    }
    /// A deadline passing on a program that has drawn at least the
    /// floor is not a failure: the program is up and still drawing.
    /// The run goes on without the steps that type into the pane and
    /// ends [`OpOutcome::DrawnLate`].
    pub fn or_drawn_late(mut self) -> Self {
        if let StepKind::AwaitQuiet { or_drawn_late, .. } = &mut self.kind {
            *or_drawn_late = true;
        }
        self
    }
}

impl OpRunner {
    /// `(len, drawn, painted, quiet)` for the step running now.
    fn quiet_inputs(&mut self, sid: u64) -> (u64, u64, bool, Duration) {
        let len = self.env.output_len(sid);
        if len != self.seen_len {
            self.seen_len = len;
            self.still_since = self.env.now();
            self.drew = true;
        }
        let quiet = self.env.now().duration_since(self.still_since).unwrap_or_default();
        // Counted from the line that started the program, not from
        // this step: a program quick enough to paint and go quiet
        // before the step opened has drawn nothing by this step's own
        // reckoning, and the floor is then unreachable. The quiet itself
        // is still measured from the last byte, which is the thing it is
        // about.
        let drawn = self.seen_len.saturating_sub(self.line_start());
        // `drew` is this step having seen the stream move. A program
        // that was already finished moves it no more, so what counts is
        // that the line produced bytes at all -- and the floor is what
        // says how many.
        (len, drawn, self.drew || drawn > 0, quiet)
    }

    fn line_start(&self) -> u64 {
        self.sent_len.unwrap_or(self.entered_len).min(self.entered_len)
    }

    /// Is an input box on the pane's screen; `None` = could not tell.
    ///
    /// A held pane's published frame is the picture from before the
    /// run -- often the leaving agent's own box -- so its screen is
    /// rebuilt from the output since the line instead, when that is
    /// short enough to replay.
    ///
    /// `len` is the output counter as this tick read it: the replay
    /// runs from the line to there, so bytes arriving meanwhile can
    /// neither shift its start into an escape sequence nor stretch it.
    fn box_on_screen(&self, sid: u64, len: u64) -> Option<bool> {
        self.screen_since_line(sid, len).map(|s| composer_on_screen(&s))
    }

    /// The pane's screen as the program draws it: for a held pane,
    /// rebuilt from the output since the line up to `len`.
    pub(super) fn screen_since_line(&self, sid: u64, len: u64) -> Option<String> {
        if self.op.hold_screen {
            let from = self.line_start();
            if len.saturating_sub(from) > HELD_REPLAY_MAX {
                return None;
            }
            self.env.pane_screen_of_span(sid, from, len)
        } else {
            self.env.pane_screen(sid)
        }
    }

    /// One tick of an `AwaitQuiet`; `true` = the pane has finished drawing.
    pub(super) fn await_quiet(
        &mut self,
        host: &dyn PaneSessionHost,
        label: &'static str,
        still: Duration,
        min_bytes: u64,
        or_composer: bool,
    ) -> bool {
        let sid = host.shelld_session_id();
        let (len, drawn, painted, quiet) = self.quiet_inputs(sid);
        // a dialog that is answered is not a first frame
        if self.answer_dialog(host, len, quiet) {
            return false;
        }
        let done = painted && drawn >= min_bytes && quiet >= still;
        if !done && (or_composer || min_bytes > 0) && painted && self.sample(len) {
            let grew = self.grown_over(still, len);
            // a tick is a write followed by a pause; without the pause
            // the small write may be the start of a repaint
            let paused = quiet >= TICK_PAUSE;
            if let Some(g) =
                grew.filter(|&g| paused && min_bytes > 0 && drawn >= min_bytes && g <= STATUS_TICK_BYTES)
            {
                let msg = format!(
                    "sid={sid} step={label} drew={drawn}B floor={min_bytes}B, \
                     {g}B in the last {}ms: a status line ticking",
                    still.as_millis()
                );
                host.log(LogLevel::Info, &format!("{}.quiet", self.op.name), &msg);
                return true;
            }
            let allowance = TRICKLE_BYTES_PER_SEC * still.as_millis() as u64 / 1000;
            if let Some(grew) = grew.filter(|&g| or_composer && g <= allowance)
                && self.box_on_screen(sid, len) == Some(true)
            {
                let msg = format!(
                    "sid={sid} step={label} drew={drawn}B floor={min_bytes}B, \
                     {grew}B in the last {}ms with the input box up",
                    still.as_millis()
                );
                host.log(LogLevel::Info, &format!("{}.composer", self.op.name), &msg);
                return true;
            }
        }
        if done {
            // How much a resuming CLI actually paints before it stops,
            // logged so the floor can be set from this machine's traces.
            let msg = format!("sid={sid} step={label} drew={drawn}B floor={min_bytes}B");
            host.log(LogLevel::Info, &format!("{}.quiet", self.op.name), &msg);
        }
        done
    }

    /// Handle an `AwaitQuiet` whose deadline has passed; `true` = handled.
    ///
    /// Either way the line that ends the step says what both of its
    /// conditions saw, so a wait that runs out names its cause.
    pub(super) fn quiet_ran_out(&mut self, host: &dyn PaneSessionHost, elapsed: Duration) -> bool {
        let Some(step) = self.op.steps.get(self.at) else { return false };
        let StepKind::AwaitQuiet { still, min_bytes, or_composer, or_drawn_late } = step.kind else {
            return false;
        };
        if step.proceed_on_timeout || step.timeout.is_none_or(|l| elapsed < l) {
            return false;
        }
        let label = step.label;
        let sid = host.shelld_session_id();
        let (len, drawn, painted, quiet) = self.quiet_inputs(sid);
        let missed = Missed {
            drawn,
            floor: min_bytes,
            quiet,
            still,
            grew: self.grown_over(still, len),
            boxed: self.box_on_screen(sid, len),
            or_composer,
        };
        if or_drawn_late && painted && drawn >= min_bytes {
            let msg = format!(
                "sid={sid} step={label} waited {}ms: {missed}; the program is up and still drawing, \
                 going on without typing into it",
                elapsed.as_millis()
            );
            host.log(LogLevel::Info, &format!("{}.drawn_late", self.op.name), &msg);
            // the figures are on the line above; the outcome line is
            // for whichever step ends the run, which may not be this one
            self.late = Some((self.at, label));
            self.advance(host);
        } else {
            self.why = Some(missed.to_string());
            self.finish(host, OpOutcome::TimedOut { step: self.at, label });
        }
        true
    }

    /// Leave out a step that types, once the first frame came late;
    /// `true` = left out.
    pub(super) fn skip_when_late(&mut self, host: &dyn PaneSessionHost, step: &Step) -> bool {
        if self.late.is_none() || !types_into_pane(&step.kind) {
            return false;
        }
        let sid = host.shelld_session_id();
        let msg = match &step.kind {
            StepKind::RestoreComposer(job) => match job.text().map(|t| t.chars().count()).filter(|&n| n > 0) {
                // nothing was held, so nothing is left out
                None => return true,
                Some(n) => format!(
                    "pane {sid} step={}: the first frame came late, their unsent line of {n} chars \
                     is not put back into a program still drawing",
                    step.label
                ),
            },
            _ => format!(
                "pane {sid} step={}: the first frame came late, not typing into a program still drawing",
                step.label
            ),
        };
        host.log(LogLevel::Info, &format!("{}.skipped", self.op.name), &msg);
        self.skipped.push(step.label);
        true
    }

    /// Take a sample if one is due, and say whether one was taken.
    fn sample(&mut self, len: u64) -> bool {
        let now = self.env.now();
        let due = self
            .samples
            .back()
            .is_none_or(|(t, _)| now.duration_since(*t).unwrap_or_default() >= SAMPLE_EVERY);
        if due {
            if self.samples.len() == SAMPLES_KEPT {
                self.samples.pop_front();
            }
            self.samples.push_back((now, len));
        }
        due
    }

    /// Output over the last `window`, once the samples reach that far.
    pub(super) fn grown_over(&self, window: Duration, len: u64) -> Option<u64> {
        let now = self.env.now();
        self.samples
            .iter()
            .rev()
            .find(|(t, _)| now.duration_since(*t).unwrap_or_default() >= window)
            .map(|(_, l)| len.saturating_sub(*l))
    }
}
