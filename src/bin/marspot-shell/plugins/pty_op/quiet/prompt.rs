//! The wait for a shell's new prompt after the interrupt that empties
//! its line, at a terminal where Ctrl-C raises no signal.
//!
//! A program that catches SIGTERM and exits non-zero leaves the
//! terminal raw, and zsh keeps the settings a job leaves behind. Ctrl-C
//! then reaches the line editor as a key: it beeps, draws nothing, or
//! sits on the line as a literal `^C` (zsh without a binding for it),
//! and no new prompt is coming. Pane 430 on 2026-12-10: claude exited
//! 143 that way, the interrupt drew nothing in five seconds, and the
//! switch stopped with claude already gone.
//!
//! So once the pane has gone still after the interrupt, drawn or not,
//! a shell holding its terminal with `ISIG` off has its line killed
//! with Ctrl-U and is typed at. Without a signal nothing can abandon
//! the line typed next.

use std::time::Duration;

use super::super::front::Front;
use super::super::{LogLevel, OpOutcome, OpRunner, PaneSessionHost, Step, StepKind, Typed};

/// Kills from the cursor back to the start of the line in zsh's and
/// bash's emacs keymaps and in vi insert mode (zsh's emacs keymap takes
/// the whole line); vi command mode has no binding for it.  The line
/// here is fresh, its cursor at the end, so that is all of it.
const KILL_LINE: &[u8] = b"\x15";

impl Step {
    /// Make this the wait for `shell`'s new prompt after an interrupt;
    /// see the module.
    pub fn or_prompt_kept(mut self, shell: i32) -> Self {
        if let StepKind::AwaitQuiet { prompt_of, .. } = &mut self.kind {
            *prompt_of = Some(shell);
        }
        self
    }
}

impl OpRunner {
    /// The pane went still after the interrupt; `true` when `shell`
    /// holds its terminal with `ISIG` off and its line has been killed
    /// (or the run ended trying).
    pub(super) fn line_kept(&mut self, host: &dyn PaneSessionHost, label: &'static str, shell: i32, drawn: u64, quiet: Duration) -> bool {
        if self.env.front(shell) != Front::Shell || self.env.signals_on(shell) != Some(false) {
            return false;
        }
        let sid = host.shelld_session_id();
        let msg = format!(
            "sid={sid} step={label} drew={drawn}B, still for {}ms; shell {shell} holds its terminal with ISIG off, \
             so the interrupt was a key: killing the line instead",
            quiet.as_millis()
        );
        host.log(LogLevel::Info, &format!("{}.prompt_kept", self.op.name), &msg);
        if let Err(err) = self.type_into(host, Typed::Bytes(KILL_LINE)) {
            self.finish(host, OpOutcome::Failed { step: self.at, label, err });
        }
        true
    }
}
