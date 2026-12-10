//! A switch that ends with claude gone from the pane starts it again.
//!
//! The switch takes claude down before it types the line that brings
//! it back, so a run that stops between the two leaves the pane at a
//! bare shell (pane 430, 2026-12-10: the wait for the shell's prompt
//! ran out and nothing restarted claude). The same conversation is
//! started again, with what the person had typed given back: on the
//! account the switch was for while its line was never typed, on the
//! account it came from once that line was typed and the run still
//! failed, or when the target cannot take it now (no login stored, or
//! a login under way there).  On the source it runs as the source
//! claude did: its own `CLAUDE_CONFIG_DIR`, or none.
//!
//! Only a pane found at its shell is typed into: a claude still there
//! or back, a pane closed, or a login flow in the pane starts nothing.
//! Several runs may be queued on one pane; each is kept by its own run,
//! and a relaunch waits for the last of them to report.

use std::path::PathBuf;
use std::sync::Mutex;

use super::manual_pick::By;
use super::*;

#[path = "cycle_relaunch_after.rs"]
mod after;
pub(super) use after::{After, after_switch, named, relaunch_word, source_config};

/// A switch under way, kept until its run reports.
pub(super) struct Started {
    sid: u64,
    meta: BindMeta,
    to: u8,
    say: Option<String>,
    choice: CliChoice,
    /// What the person had typed, read before claude was taken down.
    held: Arc<pty_op::Job>,
    /// Where in its script claude is first taken down, and where the
    /// line for the new one is typed.
    terminate_at: usize,
    resume_at: usize,
}

impl Started {
    /// What starting claude again after `op`, the switch of pane `sid`
    /// to `to`, needs; none for a script without those steps.
    pub(super) fn of(op: &pty_op::PtyOp, sid: u64, meta: &BindMeta, to: u8, say: Option<&str>, choice: &CliChoice) -> Option<Started> {
        let at = |label: &str| op.steps.iter().position(|s| s.label == label);
        let held = op.steps.iter().find_map(|s| match &s.kind {
            pty_op::StepKind::CaptureComposer { job, .. } => Some(Arc::clone(job)),
            _ => None,
        })?;
        let (terminate_at, resume_at) = (at("terminate")?, at("resume")?);
        Some(Started { sid, meta: meta.clone(), to, say: say.map(str::to_string), choice: choice.clone(), held, terminate_at, resume_at })
    }
}

/// What a pane holds now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pane {
    Gone,
    Claude,
    /// At this shell, with no claude under it.
    Shell(i32),
}

/// Pane `sid` as the process table has it now; `claude` is the one the
/// switch took down.
pub(super) fn pane_now(sid: u64, claude: pidtree::ProcId) -> Pane {
    if still_claude(claude) {
        return Pane::Claude;
    }
    let obs = crate::observe::shared().fresh(crate::observe::NOW);
    let Some(shell) = obs.session(sid).filter(|s| s.live).and_then(|s| s.shell) else { return Pane::Gone };
    if obs.table.descendants(shell.pid).into_iter().any(looks_like_claudecode) {
        return Pane::Claude;
    }
    Pane::Shell(shell.pid)
}

/// A relaunch a switch's end asked for.
struct Owed {
    s: Started,
    profile: u8,
    why: &'static str,
}

/// Switches under way, relaunches under way, and how their runs ended.
/// Each run has its own number; bounded by the runs in flight, and a
/// closed pane's are dropped.
pub(super) struct Relaunch {
    next: u64,
    started: IdMap<u64, Started>,
    /// Relaunches under way: the pane, and the account.
    running: IdMap<u64, (u64, u8)>,
    /// By pane: the relaunch the last switch that wanted one asked for,
    /// until no run of the pane is left to report.
    owed: IdMap<u64, Owed>,
    pub(super) ends: Arc<Mutex<Vec<(u64, pty_op::OpOutcome)>>>,
    /// What a pane holds now; a test gives its own.
    pub(super) pane: fn(u64, pidtree::ProcId) -> Pane,
}

impl Default for Relaunch {
    fn default() -> Self {
        Relaunch { next: 0, started: IdMap::default(), running: IdMap::default(), owed: IdMap::default(), ends: Arc::default(), pane: pane_now }
    }
}

impl Relaunch {
    /// `op`, numbered, reporting its end here.
    fn reporting(&mut self, op: pty_op::PtyOp) -> (u64, pty_op::PtyOp) {
        self.next += 1;
        let (run, ends) = (self.next, Arc::clone(&self.ends));
        (run, op.on_end(Arc::new(move |o| ends.lock().unwrap().push((run, o.clone())))))
    }

    /// A run of pane `sid` is still to report.
    fn pending(&self, sid: u64) -> bool {
        self.started.values().any(|s| s.sid == sid) || self.running.values().any(|r| r.0 == sid)
    }

    /// Forget the panes that are not `open`.
    pub(super) fn retain(&mut self, open: impl Fn(u64) -> bool) {
        self.started.retain(|_, s| open(s.sid));
        self.running.retain(|_, r| open(r.0));
        self.owed.retain(|sid, _| open(*sid));
    }
}

impl ClaudecodePlugin {
    /// Keep what starting claude again after the switch `op` needs, and
    /// have its run report here.
    pub(super) fn track_switch(&mut self, started: Option<Started>, op: pty_op::PtyOp) -> pty_op::PtyOp {
        let Some(started) = started else { return op };
        let (run, op) = self.relaunch.reporting(op);
        self.relaunch.started.insert(run, started);
        op
    }

    /// The switch last tracked was not handed to the host after all.
    pub(super) fn untrack_switch(&mut self) {
        self.relaunch.started.remove(&self.relaunch.next);
    }

    pub(super) fn relaunch_pending(&self) -> bool {
        !self.relaunch.ends.lock().unwrap().is_empty()
    }

    /// Act on every switch and relaunch run that ended since the last tick.
    pub(super) fn settle_cycle_ends(&mut self, host: &dyn PluginHost) {
        let ended = std::mem::take(&mut *self.relaunch.ends.lock().unwrap());
        for (run, outcome) in ended {
            let sid = if let Some((sid, profile)) = self.relaunch.running.remove(&run) {
                let (level, tag) = if outcome.is_done() { (LogLevel::Info, "cycle.relaunch_done") } else { (LogLevel::Warn, "cycle.relaunch_failed") };
                host.log(level, tag, &format!("pane {sid} on {}: {outcome:?}", named(profile)));
                sid
            } else if let Some(s) = self.relaunch.started.remove(&run) {
                let sid = s.sid;
                if let After::Relaunch { profile, why } = after_switch(&outcome, s.terminate_at, s.resume_at, s.meta.profile_num, s.to) {
                    self.relaunch.owed.insert(sid, Owed { s, profile, why });
                }
                sid
            } else {
                continue;
            };
            if self.relaunch.pending(sid) {
                continue;
            }
            if let Some(o) = self.relaunch.owed.remove(&sid) {
                self.relaunch_if_gone(host, sid, o, &outcome);
            }
        }
    }

    fn relaunch_if_gone(&mut self, host: &dyn PluginHost, sid: u64, o: Owed, outcome: &pty_op::OpOutcome) {
        let (s, why) = (&o.s, o.why);
        let line = format!("pane {sid}: switch {} → {} ended {outcome:?}", named(s.meta.profile_num), named(s.to));
        let closed = matches!(outcome, pty_op::OpOutcome::Cancelled("pane closed"));
        let pane = if closed { Pane::Gone } else { (self.relaunch.pane)(sid, s.meta.claude) };
        let shell = match pane {
            Pane::Shell(shell) => shell,
            Pane::Claude => return host.log(LogLevel::Info, "cycle.relaunch_not_needed", &format!("{line}; claude is in the pane")),
            Pane::Gone => return host.log(LogLevel::Info, "cycle.relaunch_not_needed", &format!("{line}; the pane is gone")),
        };
        if self.rules.logins.busy(sid, None) {
            return host.log(LogLevel::Warn, "cycle.relaunch_held", &format!("{line}; the pane is in a login flow, nothing typed"));
        }
        let Some((profile, config)) = self.relaunch_where(sid, s, o.profile) else {
            return host.log(LogLevel::Warn, "cycle.relaunch_nowhere", &format!("{line}; neither account can take {} now", s.meta.uuid));
        };
        // the switch's own script from the line on: what the person had
        // typed goes back once claude is reading input
        let (m, word) = (&s.meta, relaunch_word(profile, s.to, s.say.as_deref()));
        let card = pty_op::card::Card::restore("claude", s.choice.model.as_deref(), m.project_dir.as_deref(), &m.uuid);
        let op = pty_op::PtyOp::new("cc.cycle_relaunch").hold_screen(true).badge(format!("→ {}", named(profile))).card(card);
        let (held, project) = (Some(Arc::clone(&s.held)), m.project_dir.as_deref());
        let op = resume_in(op, config.as_deref(), word.as_deref(), &m.uuid, m.has_transcript, shell, project, &s.choice, sid, held);
        let Some(op) = op else {
            return host.log(LogLevel::Warn, "cycle.relaunch_no_line", &format!("{line}; no resume line for {} on {}", s.meta.uuid, named(profile)));
        };
        let op = if profile == s.to { super::cycle::arm_trust(op, &s.meta, profile, sid) } else { super::switch_trust::arm_unplaced(op, None) };
        let (run, op) = self.relaunch.reporting(op);
        let line = format!("{line}; starting {} again on {} ({why})", s.meta.uuid, named(profile));
        if let Err(e) = host.submit_pty_op(sid, op) {
            return host.log(LogLevel::Warn, "cycle.relaunch_submit_failed", &format!("{line}: {e}"));
        }
        self.relaunch.running.insert(run, (sid, profile));
        host.log(LogLevel::Warn, "cycle.relaunch", &line);
        if profile != s.to {
            self.moved_back(host, sid, s);
        }
    }

    /// The account claude starts again on, and its config directory:
    /// `wanted` while it can take it, else the other one.  The target
    /// can while a login is stored for it and none is under way there;
    /// the source, when what it ran with is known and no login is under
    /// way there.
    fn relaunch_where(&self, sid: u64, s: &Started, wanted: u8) -> Option<(u8, Option<PathBuf>)> {
        let home = PathBuf::from(std::env::var_os("HOME")?);
        let signed_in = crate::plugins::handoff::signed_in(crate::plugins::handoff::Agent::Claude).iter().any(|(n, _)| *n == s.to);
        let target = (signed_in && !self.rules.logins.busy(sid, Some(s.to))).then(|| (s.to, Some(profiles::profile_dir(&home, s.to))));
        let from = s.meta.profile_num;
        let source = source_config(&s.meta).filter(|_| !self.rules.logins.busy(sid, Some(from))).map(|c| (from, c));
        if wanted == s.to { target.or(source) } else { source.or(target) }
    }

    /// Pane `sid` went back to the account its switch `s` came from:
    /// what named the target is corrected.  The `moved` fact written
    /// for the switch stays; a correcting one follows it.  A source with
    /// no number (its own unrecognised directory) gets no fact and no
    /// lease, but the target is still taken off the pane.
    fn moved_back(&mut self, host: &dyn PluginHost, sid: u64, s: &Started) {
        let from = s.meta.profile_num;
        if from != PROFILE_UNKNOWN {
            let class = super::quota::helper_pick::claude_class(s.choice.model.as_deref());
            self.record_moved_back(host, sid, s.to, from, class);
            super::quota::helper_pick::leases::moved(sid, from, class, rooms::unix_now());
        }
        // the move that has "not landed" is the one back
        if let Some(t) = self.stranded.get_mut(&sid).filter(|t| t.last_target == Some(s.to)) {
            t.last_target = Some(from);
        }
        // a pick still holds the pane, on the account it is on
        if let Some((By::Pick, at)) = self.picks.held(sid) {
            self.picks.note(sid, at, Some(from));
            self.persist_picks(host);
        }
    }
}
