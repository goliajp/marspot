//! The shell a run types a line at, once a program is out of its way.
//!
//! [`StepKind::AwaitShell`] waits, after the program is taken down, for
//! the shell to hold its terminal.  [`StepKind::ShellBack`] asks before
//! the program is taken down whether that can happen at all: a line the
//! shell will never read must cost the run, not the program that was
//! running.

use std::time::Duration;

use marspot_proc::ProcId;

use super::{LogLevel, OpOutcome, OpRunner, PaneSessionHost, PtyOp, Step, StepKind};

impl Step {
    /// Wait for `shell` to hold its terminal; a program that still
    /// holds it at the deadline ends the run.
    pub fn await_shell(shell: i32) -> Self {
        Self {
            kind: StepKind::AwaitShell { shell },
            // A shell takes its terminal back as soon as it has reaped
            // the job that held it, which is milliseconds.
            timeout: Some(Duration::from_secs(3)),
            proceed_on_timeout: false,
            at_shell: None,
            label: "await_shell",
        }
    }

    /// Fail the run, before anything is taken down, unless ending
    /// `target` leaves `shell` holding its terminal.
    pub fn shell_back(shell: i32, target: ProcId) -> Self {
        let kind = StepKind::ShellBack { shell, target };
        Step { kind, timeout: None, proceed_on_timeout: false, at_shell: None, label: "shell_back" }
    }
}

impl PtyOp {
    /// The run's first program to take down, checked right before it is
    /// taken down: ending it must give `shell` its terminal, or the line
    /// this run types at `shell` afterwards would be refused with the
    /// program already gone.  Once per shell; a run that takes nothing
    /// down is left as it is.
    pub(crate) fn shell_back_first(mut self, shell: i32) -> Self {
        if self.steps.iter().any(|s| matches!(s.kind, StepKind::ShellBack { shell: s2, .. } if s2 == shell)) {
            return self;
        }
        let first = self.steps.iter().enumerate().find_map(|(i, s)| match s.kind {
            StepKind::Terminate { target, .. } => Some((i, target)),
            _ => None,
        });
        if let Some((i, target)) = first {
            self.steps.insert(i, Step::shell_back(shell, target));
        }
        self
    }
}

impl OpRunner {
    pub(super) fn await_shell_step(&mut self, host: &dyn PaneSessionHost, step: &Step, shell: i32, elapsed: Duration) -> bool {
        match self.env.front(shell).shell_or_why() {
            Ok(()) => true,
            // A program in front may be the one just taken down, on
            // its way out (gemini's outer process outlives its
            // worker by a moment), so it is waited out rather than
            // failed at once; at the deadline, the run says who.
            Err(err) if step.timeout.is_some_and(|t| elapsed >= t) => {
                let sid = host.shelld_session_id();
                host.log(LogLevel::Warn, &format!("{}.not_typed", self.op.name), &format!("pane {sid}: {err}"));
                self.finish(host, OpOutcome::Failed { step: self.at, label: step.label, err });
                true
            }
            Err(_) => false,
        }
    }

    /// One look; `true` either way, since the step never waits.
    pub(super) fn shell_back_step(&mut self, host: &dyn PaneSessionHost, label: &'static str, shell: i32, target: ProcId) -> bool {
        if let Err(err) = self.env.hands_back(shell, target) {
            let sid = host.shelld_session_id();
            let msg = format!("pane {sid}: {err}; pid {} left running", target.pid);
            host.log(LogLevel::Warn, &format!("{}.not_typed", self.op.name), &msg);
            self.finish(host, OpOutcome::Failed { step: self.at, label, err });
        }
        true
    }
}

#[cfg(test)]
#[path = "shell_back_tests.rs"]
pub(in crate::plugins) mod tests;

#[cfg(test)]
#[path = "prompt_kept_tests.rs"]
mod prompt_kept_tests;
