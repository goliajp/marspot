//! The pane lock a run holds, and the card the core draws over the pane
//! for it.
//!
//! A run that locks the keyboard ([`PtyOp::lock_keys`]) has the pane to
//! itself from its first tick to its end, except while it waits on the
//! person ([`StepKind::AwaitUser`]): that wait is the pane put away, not
//! marspot working in it.  For each stretch of work the core is told
//! `PaneBusy`, and `PaneFree` when it ends, with the step and the reason
//! when it failed.  The core drops the person's input meanwhile.
//!
//! Every stretch has a bound worked out from the deadlines of the steps
//! left in it.  Past it the run ends as timed out, here, and the core
//! lets go on its own a little later still, so neither a step without a
//! deadline nor a shell that died mid-run leaves a pane locked.  The
//! bound is kept on the monotonic clock: a machine asleep for an hour,
//! or a wall clock set back, neither ends a run nor lengthens its lock.
//! The wall clock only stamps when the stretch began, for the card.
//!
//! What the card says (what, why, which steps) is the caller's, given
//! with [`PtyOp::card`]; a run without one shows as plain work.  Each
//! step the card lists starts at the run's step of the label it names.

use std::time::{Duration, Instant, SystemTime};

use marspot::shell_proto::{BusyEnd, BusyStep, BusyStepKind, BusyVerb, BusyWhy, PaneBusy, PaneFree};

use super::busy::{now_ms, BusyDecl};
use super::{LogLevel, OpOutcome, OpRunner, PaneSessionHost, PtyOp, StepKind, LATE_EMPTY_GRACE};

/// A step the card lists, and the label of the run's step it starts at.
#[derive(Clone, Debug)]
pub struct CardStep {
    pub kind: BusyStepKind,
    pub arg: String,
    pub from: &'static str,
}

impl CardStep {
    pub fn new(kind: BusyStepKind, from: &'static str) -> Self {
        Self { kind, arg: String::new(), from }
    }
    pub fn with(kind: BusyStepKind, arg: impl Into<String>, from: &'static str) -> Self {
        Self { kind, arg: arg.into(), from }
    }
}

/// What the card over a run's pane says.
#[derive(Clone, Debug)]
pub struct Card {
    pub verb: BusyVerb,
    pub why: BusyWhy,
    pub why_a: String,
    pub why_b: String,
    pub agent: String,
    pub model: String,
    pub dir: String,
    pub steps: Vec<CardStep>,
}

impl Card {
    pub fn new(verb: BusyVerb) -> Self {
        Self {
            verb,
            why: BusyWhy::None,
            why_a: String::new(),
            why_b: String::new(),
            agent: String::new(),
            model: String::new(),
            dir: String::new(),
            steps: Vec::new(),
        }
    }
    pub fn why(mut self, why: BusyWhy, a: impl Into<String>, b: impl Into<String>) -> Self {
        (self.why, self.why_a, self.why_b) = (why, a.into(), b.into());
        self
    }
    /// Which agent, on which model (its short label), in which directory.
    pub fn of(mut self, agent: &str, model: Option<&str>, dir: Option<&str>) -> Self {
        self.agent = agent.to_string();
        self.model = model.map(short_model).unwrap_or_default();
        self.dir = dir.unwrap_or_default().to_string();
        self
    }
    pub fn step(mut self, s: CardStep) -> Self {
        self.steps.push(s);
        self
    }
}

/// A conversation id as the card shows it: its first eight characters.
pub fn conversation(id: &str) -> String {
    id.chars().take(8).collect()
}

/// The labels of a switch's run steps where quitting, starting on the
/// new account and resuming begin.
pub struct SwitchSteps {
    pub quit: &'static str,
    pub start: &'static str,
    pub resume: &'static str,
}

impl Card {
    /// An agent brought back after the machine restarted, in the shape
    /// every restore runs: the line typed at a new shell (`resume`), the
    /// agent coming up (`await_process`).
    pub fn restore(agent: &str, model: Option<&str>, dir: Option<&str>, conv: &str) -> Self {
        Card::new(BusyVerb::Restoring)
            .why(BusyWhy::MachineRestarted, "", "")
            .of(agent, model, dir)
            .step(CardStep::with(BusyStepKind::StartShell, dir.unwrap_or_default(), ""))
            .step(CardStep::new(BusyStepKind::ApplyLaunchArgs, "resume"))
            .step(CardStep::with(BusyStepKind::ResumeConversation, conversation(conv), "await_process"))
    }

    /// An agent's conversation moved from account `from` to `to`; a
    /// move the person did not ask for was announced first.
    pub fn switch(agent: &str, model: Option<&str>, dir: Option<&str>, (why, from, to): (BusyWhy, &str, &str), conv: &str, at: SwitchSteps) -> Self {
        let mut card = Card::new(BusyVerb::SwitchingAccount).why(why, from, to).of(agent, model, dir);
        if why != BusyWhy::AccountAsked {
            card = card.step(CardStep::new(BusyStepKind::NoticeSent, ""));
        }
        card.step(CardStep::with(BusyStepKind::QuitAgent, agent, at.quit))
            .step(CardStep::with(BusyStepKind::StartOn, to, at.start))
            .step(CardStep::with(BusyStepKind::ResumeConversation, conversation(conv), at.resume))
    }
}

/// `claude-fable-5-2[1m]` → `fable5.2`: what the card has room for.
/// Another agent's model id is already short and stays as it is.
pub fn short_model(id: &str) -> String {
    let id = id.split('[').next().unwrap_or(id);
    let Some(rest) = id.strip_prefix("claude-") else { return id.to_string() };
    let mut parts = rest.split('-');
    let name = parts.next().unwrap_or(rest);
    let digits = |p: &&str| !p.is_empty() && p.len() <= 2 && p.chars().all(|c| c.is_ascii_digit());
    let version: Vec<&str> = parts.take_while(digits).collect();
    if version.is_empty() { name.to_string() } else { format!("{name}{}", version.join(".")) }
}

/// How long a stretch of work from step `from` may take: each step's
/// deadline (a step that goes on when its deadline passes may wait
/// [`LATE_EMPTY_GRACE`] times it), a minute for one without, and some
/// slack; at most a quarter of an hour, or what a sandbox asks.
pub(super) fn stretch_bound(op: &PtyOp, from: usize) -> Duration {
    let steps = op.steps.iter().skip(from).take_while(|s| !matches!(s.kind, StepKind::AwaitUser));
    let sum: Duration = steps
        .map(|s| match s.timeout {
            Some(t) if s.proceed_on_timeout => t * LATE_EMPTY_GRACE,
            Some(t) => t,
            None => Duration::from_secs(60),
        })
        .sum();
    let bound = (sum + Duration::from_secs(10)).max(op.wake_bound.unwrap_or_default()).min(Duration::from_secs(15 * 60));
    dev_bound().map_or(bound, |d| bound.min(d))
}

/// Sandbox only (`MARSPOT_DEV_BUSY_BOUND_MS`): a shorter bound, for a
/// test that waits one out.
fn dev_bound() -> Option<Duration> {
    std::env::var_os("MARSPOT_DEV_SANDBOX")?;
    std::env::var("MARSPOT_DEV_BUSY_BOUND_MS").ok()?.parse().ok().map(Duration::from_millis)
}

/// Where the stretch of work from step `from` ends: at the next wait on
/// the person, or past the last step.
fn stretch_end(op: &PtyOp, from: usize) -> usize {
    op.steps.iter().skip(from).position(|s| matches!(s.kind, StepKind::AwaitUser)).map_or(op.steps.len(), |i| from + i)
}

/// How much later than the run's own bound the core lets go.
pub(super) const CORE_SLACK: Duration = Duration::from_secs(5);

/// The run's lock while a stretch of work holds it.
pub(super) struct Held {
    /// When the stretch began, monotonic: its bound is kept on this.
    since: Instant,
    /// The same moment by the wall clock, for the core's card only.
    started: SystemTime,
    bound: Duration,
    /// The step the stretch ends at; a run past it was woken between
    /// two ticks and is in a stretch of its own.
    end: usize,
    /// The card step last told.
    told: Option<u8>,
}

impl OpRunner {
    fn working(&self) -> bool {
        self.op.lock_keys && self.finished.is_none() && !self.is_awaiting_user() && self.at < self.op.steps.len()
    }

    /// Which of the card's steps runs at run step `at`: the last whose
    /// run step has been reached.  A step from no label (`""`) was done
    /// before the run began.
    fn card_step(&self, at: usize) -> u8 {
        let Some(card) = &self.op.card else { return 0 };
        let start = |s: &CardStep| if s.from.is_empty() { Some(0) } else { self.op.index_of(s.from) };
        card.steps.iter().rposition(|s| start(s).is_some_and(|i| i <= at)).unwrap_or(0) as u8
    }

    fn busy_of(&self, started: SystemTime, bound: Duration, current: u8) -> PaneBusy {
        let default = Card::new(BusyVerb::Working);
        let card = self.op.card.as_ref().unwrap_or(&default);
        PaneBusy {
            verb: card.verb,
            why: card.why,
            why_a: card.why_a.clone(),
            why_b: card.why_b.clone(),
            agent: card.agent.clone(),
            model: card.model.clone(),
            dir: card.dir.clone(),
            steps: card.steps.iter().map(|s| BusyStep { kind: s.kind, arg: s.arg.clone() }).collect(),
            current,
            started_ms: now_ms(started),
            bound_ms: (bound + CORE_SLACK).as_millis().min(u32::MAX as u128) as u32,
        }
    }

    /// Once a tick: take the lock when a stretch of work starts, say the
    /// step when it moves on, let go when the run waits on the person.
    /// True when the stretch ran past its bound and the run was ended.
    pub(super) fn lock_tick(&mut self, host: &dyn PaneSessionHost) -> bool {
        let working = self.working();
        if !working {
            if self.held.take().is_some() {
                super::busy::declare(host.shelld_session_id(), BusyDecl::Free(PaneFree { end: BusyEnd::Done, step: 0, detail: String::new() }));
            }
            return false;
        }
        let now = self.env.instant();
        let at = self.at;
        let held = match self.held.as_mut().filter(|h| at <= h.end) {
            Some(h) => h,
            None => self.held.insert(Held { since: now, started: self.env.now(), bound: stretch_bound(&self.op, at), end: stretch_end(&self.op, at), told: None }),
        };
        let (since, started, bound, told) = (held.since, held.started, held.bound, held.told);
        if now.saturating_duration_since(since) >= bound {
            let label = self.op.steps.get(self.at).map_or("end", |s| s.label);
            let said = format!("pane {} ran past {bound:?} at {label}", host.shelld_session_id());
            host.log(LogLevel::Warn, &format!("{}.over_bound", self.op.name), &said);
            self.over_bound = true;
            self.finish(host, OpOutcome::TimedOut { step: self.at, label });
            return true;
        }
        let current = self.card_step(self.at);
        if told != Some(current) {
            let busy = self.busy_of(started, bound, current);
            if let Some(h) = self.held.as_mut() {
                h.told = Some(current);
            }
            super::busy::declare(host.shelld_session_id(), BusyDecl::Busy(busy));
        }
        false
    }

    /// The run ended with `outcome`: the lock comes off, saying what failed.
    pub(super) fn lock_end(&mut self, host: &dyn PaneSessionHost, outcome: &OpOutcome) {
        if self.held.take().is_none() {
            return;
        }
        let step = match outcome {
            OpOutcome::TimedOut { step, .. } | OpOutcome::Failed { step, .. } => self.card_step(*step),
            _ => self.card_step(self.at),
        };
        let (end, detail) = match outcome {
            OpOutcome::Done | OpOutcome::DrawnLate { .. } => (BusyEnd::Done, String::new()),
            OpOutcome::TimedOut { .. } if self.over_bound => (BusyEnd::OverBound, String::new()),
            OpOutcome::TimedOut { label, .. } => (BusyEnd::TimedOut, label.to_string()),
            OpOutcome::Cancelled(why) => (BusyEnd::Cancelled, why.to_string()),
            OpOutcome::Failed { err, .. } => (BusyEnd::Failed, err.clone()),
        };
        super::busy::declare(host.shelld_session_id(), BusyDecl::Free(PaneFree { end, step, detail }));
    }
}

/// The card steps of `op` that start at a label none of its run steps
/// has: they would never be marked as running.
#[cfg(test)]
pub(crate) fn unmapped(op: &PtyOp) -> Vec<&'static str> {
    let steps = op.card.as_ref().map_or(&[][..], |c| &c.steps[..]);
    steps.iter().map(|s| s.from).filter(|f| !f.is_empty() && op.index_of(f).is_none()).collect()
}

#[cfg(test)]
#[path = "card_tests.rs"]
mod tests;
