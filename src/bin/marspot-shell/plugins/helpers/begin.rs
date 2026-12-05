//! A helper's start in its pane: the line that runs its script, typed
//! at the shell, with the pane locked from before the line until the
//! agent is past its first screens (`settle`).  Nothing the person
//! types in between reaches the shell the line is typed at, or the
//! agent's first screens.

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use marspot::shell_proto::{BusyEnd, BusyStep, BusyStepKind, BusyVerb, BusyWhy, PaneBusy, PaneFree};
use marspot_peer::control::{AgentKind, HelperStartArgs, Reject};

use super::super::table::Event;
use super::super::{launch, settle};
use super::Service;
use crate::pane_control::helpers_port::Port;
use crate::plugins::pty_op::busy::{self, now_ms, BusyDecl};
use crate::plugins::pty_op::card::short_model;

/// How long a new pane's shell may take to show its prompt.
const PROMPT_WITHIN: Duration = Duration::from_secs(10);
/// The longest the pane stays locked: the prompt, the line, the first
/// screens and kimi's task.
const BOUND: Duration = Duration::from_secs(120);

/// The card step running while the agent is at its first screens.
const AT_FIRST_SCREEN: u8 = 3;

impl Service {
    /// Run the script in the pane of helper `sid`, started for `a` in
    /// `cwd` by pane `parent`.
    pub(super) fn begin(&self, port: &mut Port, sid: u64, a: &HelperStartArgs, (cwd, parent): (&str, &str), deferred: bool) -> Result<(), Reject> {
        let card = lock(sid, (a.agent, a.model.as_deref()), cwd, parent);
        let pos = port.type_at_prompt(sid, &launch::start_line(&self.0.dir_of(sid)), PROMPT_WITHIN).inspect_err(|r| free(sid, Some(&r.message)))?;
        typed(sid, card);
        if a.agent != AgentKind::Kimi && !deferred {
            self.0.record(sid, Event::TaskDelivered);
        }
        settle::settle(Arc::clone(&self.0), sid, a.agent, pos);
        Ok(())
    }
}

/// The lock on helper `sid` comes off; `failed` says why when it did.
pub(in crate::plugins::helpers) fn free(sid: u64, failed: Option<&str>) {
    let free = match failed {
        None => PaneFree { end: BusyEnd::Done, step: 0, detail: String::new() },
        Some(why) => PaneFree { end: BusyEnd::Failed, step: AT_FIRST_SCREEN, detail: why.to_string() },
    };
    busy::declare(sid, BusyDecl::Free(free));
}

/// Lock helper `sid`'s pane before its start line is typed; the card,
/// for [`typed`].
pub(in crate::plugins::helpers) fn lock(sid: u64, (agent, model): (AgentKind, Option<&str>), cwd: &str, parent: &str) -> PaneBusy {
    let card = card((agent, model), cwd, parent);
    busy::declare(sid, BusyDecl::Busy(card.clone()));
    card
}

/// The start line is in: the agent is at its first screens.
pub(in crate::plugins::helpers) fn typed(sid: u64, mut card: PaneBusy) {
    card.current = AT_FIRST_SCREEN;
    busy::declare(sid, BusyDecl::Busy(card));
}

fn card((agent, model): (AgentKind, Option<&str>), cwd: &str, parent: &str) -> PaneBusy {
    let agent = agent.as_str();
    let step = |kind, arg: &str| BusyStep { kind, arg: arg.to_string() };
    PaneBusy {
        verb: BusyVerb::StartingHelper,
        why: BusyWhy::HelperAsked,
        why_a: parent.to_string(),
        why_b: String::new(),
        agent: agent.to_string(),
        model: model.map(short_model).unwrap_or_default(),
        dir: cwd.to_string(),
        steps: vec![
            step(BusyStepKind::StartShell, cwd),
            step(BusyStepKind::ApplyLaunchArgs, ""),
            step(BusyStepKind::StartAgent, agent),
            step(BusyStepKind::FirstScreen, ""),
        ],
        current: 1,
        started_ms: now_ms(SystemTime::now()),
        bound_ms: BOUND.as_millis() as u32,
    }
}
