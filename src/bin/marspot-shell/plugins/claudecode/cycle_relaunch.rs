//! A switch that ends with claude gone from the pane starts it again.
//!
//! The switch takes claude down before it types the line that brings
//! it back, so a run that stops between the two leaves the pane at a
//! bare shell (pane 430, 2026-12-10: the wait for the shell's prompt
//! ran out and nothing restarted claude). The same conversation is
//! started again: on the account the switch was for while its line was
//! never typed, on the account it came from once that line was typed
//! and the run still failed. Once per switch; a run that finds claude
//! already in the pane types nothing.

use std::sync::Mutex;

use super::cycle_op::relaunch_op;
use super::*;

/// A switch under way, kept until its run reports.
pub(super) struct Started {
    pub(super) meta: BindMeta,
    pub(super) to: u8,
    pub(super) say: Option<String>,
    pub(super) choice: CliChoice,
    pub(super) shell: i32,
    /// Where in its script claude is first taken down, and where the
    /// line for the new one is typed.
    pub(super) terminate_at: usize,
    pub(super) resume_at: usize,
}

/// Switches under way, relaunches under way, and how their runs ended.
#[derive(Default)]
pub(super) struct Relaunch {
    started: IdMap<u64, Started>,
    /// Panes with a relaunch running, and the account it is for.
    running: IdMap<u64, u8>,
    pub(super) ends: Arc<Mutex<Vec<(u64, pty_op::OpOutcome)>>>,
}

/// What a switch's end leaves to do.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum After {
    /// claude was never taken down, or is back.
    Nothing,
    /// Start it again on this account.
    Relaunch { profile: u8, why: &'static str },
}

/// What to do after a switch from `from` to `to` ended with `outcome`.
pub(super) fn after_switch(outcome: &pty_op::OpOutcome, terminate_at: usize, resume_at: usize, from: u8, to: u8) -> After {
    use pty_op::OpOutcome as O;
    match outcome {
        O::Done | O::DrawnLate { .. } => After::Nothing,
        O::TimedOut { step, .. } | O::Failed { step, .. } if *step < terminate_at => After::Nothing,
        O::TimedOut { step, .. } | O::Failed { step, .. } if *step <= resume_at => {
            After::Relaunch { profile: to, why: "the switch stopped before its line was typed" }
        }
        O::TimedOut { .. } | O::Failed { .. } => {
            After::Relaunch { profile: from, why: "the switch's line was typed and claude did not come up" }
        }
        O::Cancelled(_) => After::Relaunch { profile: from, why: "the switch was cancelled" },
    }
}

/// What claude is told when it comes back on `profile`.
pub(super) fn relaunch_word(profile: u8, to: u8, switch_word: Option<&str>) -> Option<String> {
    if profile == to {
        return switch_word.map(str::to_string);
    }
    Some(crate::plugins::handoff::after_failed_switch(&format!("P{to}")))
}

impl ClaudecodePlugin {
    /// Keep what a relaunch of the switch `op` on `sid` needs, and have
    /// its run report here.
    pub(super) fn track_switch(&mut self, sid: u64, op: pty_op::PtyOp, started: impl FnOnce(usize, usize) -> Started) -> pty_op::PtyOp {
        let at = |label: &str| op.steps.iter().position(|s| s.label == label);
        let (Some(terminate_at), Some(resume_at)) = (at("terminate"), at("resume")) else { return op };
        self.relaunch.started.insert(sid, started(terminate_at, resume_at));
        let ends = Arc::clone(&self.relaunch.ends);
        op.on_end(Arc::new(move |o| ends.lock().unwrap().push((sid, o.clone()))))
    }

    /// The switch on `sid` was not handed to the host after all.
    pub(super) fn untrack_switch(&mut self, sid: u64) {
        self.relaunch.started.remove(&sid);
    }

    pub(super) fn relaunch_pending(&self) -> bool {
        !self.relaunch.ends.lock().unwrap().is_empty()
    }

    /// Act on every switch and relaunch run that ended since the last tick.
    pub(super) fn settle_cycle_ends(&mut self, host: &dyn PluginHost) {
        let ended = std::mem::take(&mut *self.relaunch.ends.lock().unwrap());
        for (sid, outcome) in ended {
            if let Some(profile) = self.relaunch.running.remove(&sid) {
                let (level, tag) = if outcome.is_done() { (LogLevel::Info, "cycle.relaunch_done") } else { (LogLevel::Warn, "cycle.relaunch_failed") };
                host.log(level, tag, &format!("pane {sid} on P{profile}: {outcome:?}"));
                continue;
            }
            let Some(s) = self.relaunch.started.remove(&sid) else { continue };
            let After::Relaunch { profile, why } = after_switch(&outcome, s.terminate_at, s.resume_at, s.meta.profile_num, s.to) else {
                continue;
            };
            self.relaunch(host, sid, &s, profile, why, &outcome);
        }
    }

    fn relaunch(&mut self, host: &dyn PluginHost, sid: u64, s: &Started, profile: u8, why: &str, outcome: &pty_op::OpOutcome) {
        let word = relaunch_word(profile, s.to, s.say.as_deref());
        let m = &s.meta;
        let op = relaunch_op(word.as_deref(), &m.uuid, m.has_transcript, profile, s.shell, m.project_dir.as_deref(), &s.choice, sid)
            .map(|op| super::cycle::arm_trust(op, m, profile, sid));
        let Some(op) = op else {
            host.log(LogLevel::Warn, "cycle.relaunch_no_line", &format!("pane {sid}: no resume line for {} on P{profile}", m.uuid));
            return;
        };
        let ends = Arc::clone(&self.relaunch.ends);
        let op = op.on_end(Arc::new(move |o| ends.lock().unwrap().push((sid, o.clone()))));
        let line = format!(
            "pane {sid}: switch P{} → P{} ended {outcome:?}; starting {} again on P{profile} ({why})",
            m.profile_num, s.to, m.uuid
        );
        match host.submit_pty_op(sid, op) {
            Ok(()) => {
                self.relaunch.running.insert(sid, profile);
                host.log(LogLevel::Warn, "cycle.relaunch", &line);
            }
            Err(e) => host.log(LogLevel::Warn, "cycle.relaunch_submit_failed", &format!("{line}: {e}")),
        }
    }
}
