//! The line the keeper types to start a kept pane's agent, and how its
//! agent is told from other programs.

use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use marspot_proc::ProcRow;
use marspot_term::kept_panes::Kept;

use super::trust;
use crate::plugins::cold_restore as cold;
use crate::plugins::{LogLevel, PluginHost};
use crate::plugins::handoff::launch_line::{self, Launch, Resume};
use crate::plugins::handoff::{self, Agent};
use crate::plugins::pty_op;
use crate::plugins::usage::for_helpers::{self, Credits, HELPER_HOURS, Pick, Want};

pub(super) fn agent_of(key: &str) -> Option<Agent> {
    [Agent::Claude, Agent::Codex, Agent::Gemini, Agent::Kimi].into_iter().find(|a| a.key() == key)
}

pub(super) fn looks_like(a: Agent) -> fn(&ProcRow) -> bool {
    match a {
        Agent::Claude => crate::plugins::claudecode::looks_like_claudecode,
        Agent::Codex => crate::plugins::codex::looks_like_codex,
        Agent::Gemini => crate::plugins::gemini::looks_like_gemini,
        Agent::Kimi => crate::plugins::kimi::looks_like_kimi,
    }
}

impl super::KeptPlugin {
    /// Hand the start of `k`'s agent in pane `sid`, as the keeper's
    /// thread made it, to the pane's ops.
    pub(super) fn submit(&mut self, host: &dyn PluginHost, k: &Kept, sid: u64, op: Result<pty_op::PtyOp, NoStart>, now: Instant) {
        let op = match op {
            Ok(op) => op,
            Err(NoStart::Account(why)) => return self.wait_for_account(host, k, sid, &why, now),
            Err(NoStart::Line) => {
                host.log(LogLevel::Warn, "no_line", &format!("pane {sid}: {} cannot be started: its line cannot be made or quoted", k.agent));
                return;
            }
        };
        self.unusable.remove(&sid);
        match host.submit_pty_op(sid, op) {
            Ok(()) => {
                self.pace.note_start();
                host.log(LogLevel::Info, "start", &format!("pane {sid}: starting {} in {}", k.agent, k.cwd));
                if k.agent == "claude" {
                    let w = trust::Watch { sid, dir: k.cwd.clone().into(), allow: k.extra.trust_dir, starter: k.extra.starter, by: trust::By::Keeper };
                    trust::watch(w);
                }
            }
            Err(e) => host.log(LogLevel::Warn, "submit_failed", &format!("pane {sid}: {e}")),
        }
    }
}

/// Why the keeper's thread made no start line.
#[derive(Debug)]
pub(crate) enum NoStart {
    /// The pane's own account cannot be used now (there is no such
    /// account, or nobody is logged in to it), or a pane with no account
    /// of its own finds none to pick.  Asked again later.
    Account(String),
    /// A line that cannot be made or quoted.
    Line,
}

/// Type `k`'s agent at the pane's idle shell, on its account and model.
/// On the keeper's thread: choosing the account may wait on a lock.
pub(super) fn start_op(k: &Kept, sid: u64, shell: marspot_proc::ProcId) -> Result<pty_op::PtyOp, NoStart> {
    let agent = agent_of(&k.agent).ok_or(NoStart::Line)?;
    // the keeper's start records no helper, so a stop given here would
    // never be looked at: where credits are held, only an account whose
    // credits cannot pay takes it
    let want = Want { unwatched: true, ..Want::new(credits_of(k), HELPER_HOURS, k.model.is_some()) };
    let home = match k.profile {
        // an account nobody is logged in to is refused here; the keeper
        // asks again with a growing wait (`KeptPlugin::wait_for_account`)
        Some(n) => {
            let home = handoff::named(agent, n).map_err(NoStart::Account)?;
            if let Some(r) = for_helpers::credits::held_on(agent, n, k.model.as_deref(), &want) {
                return Err(NoStart::Account(for_helpers::credits::held_there_text(agent.key(), k.model.as_deref(), &r)));
            }
            home
        }
        None => match for_helpers::pick_account(agent, k.model.as_deref(), want) {
            Pick::Account(a) => a.dir,
            // every account refuses it now or nobody is logged in to
            // one: asked again on the same growing wait
            Pick::NoAccount(r) => return Err(NoStart::Account(for_helpers::no_account_text(agent.key(), k.model.as_deref(), &r))),
        },
    };
    let model = k.model.clone().or_else(|| launch_line::model_for(agent, &home, Resume::New, None));
    let flags = handoff::launch_flags::for_pane(k.sid.unwrap_or(sid), sid, agent, Some(&k.cwd));
    let words = flags.words();
    let launch = Launch { resume: Resume::New, model: model.as_deref(), flags: &words };
    let command = || launch_line::agent_command(agent, Path::new(&home), &launch);
    let command = match agent {
        // a new kimi session takes its home's default mode, which may ask
        // less than the pane's last kimi did
        Agent::Kimi => match crate::plugins::kimi::restart(crate::plugins::kimi::Restart::Pane(k.sid.unwrap_or(sid)), command) {
            Ok(c) => c,
            Err(why) => {
                let card = pty_op::card::Card::new(marspot::shell_proto::BusyVerb::ReopeningKept).why(marspot::shell_proto::BusyWhy::KeptGone, "", "").of(&k.agent, model.as_deref(), Some(&k.cwd));
                return Ok(crate::plugins::kimi::refused_op("kept.keep_open", card, &k.agent, why));
            }
        },
        _ => command().ok_or(NoStart::Line)?,
    };
    let line = command.in_dir(Some(k.cwd.clone())).to_bytes().ok_or(NoStart::Line)?;
    let (pid, from, looks) = (shell.pid, cold::started(shell), looks_like(agent));
    flags.op(
        pty_op::PtyOp::new("kept.keep_open")
            .card(kept_card(&k.agent, model.as_deref(), &k.cwd))
            .step(pty_op::Step::stop_if_process(pid, looks))
            .step(pty_op::Step::await_shell(pid).timeout(Duration::from_secs(5)))
            .step(pty_op::Step::stop_if_process(pid, looks))
            .step(pty_op::Step::untouched(from, SystemTime::now() + Duration::from_secs(60)))
            .step(pty_op::Step::send(line).named("start").at_shell(pid))
            .step(pty_op::Step::await_process(pid, looks).timeout(Duration::from_secs(30))),
    )
    .ok_or(NoStart::Line)
}

/// What `k`'s agent may do where only paid credits are left: a pane
/// under no other pane is a person's and keeps what it had; a helper's
/// shadow pane goes by the setting, as the helper did.
fn credits_of(k: &Kept) -> Credits {
    if k.extra.parent.is_none() { Credits::Kept } else { Credits::now() }
}

/// The card over a kept pane its agent is started in again.
fn kept_card(agent: &str, model: Option<&str>, cwd: &str) -> pty_op::card::Card {
    use marspot::shell_proto::{BusyStepKind, BusyVerb, BusyWhy};
    use pty_op::card::{Card, CardStep};
    Card::new(BusyVerb::ReopeningKept)
        .why(BusyWhy::KeptGone, "", "")
        .of(agent, model, Some(cwd))
        .step(CardStep::with(BusyStepKind::StartShell, cwd, ""))
        .step(CardStep::new(BusyStepKind::ApplyLaunchArgs, "start"))
        .step(CardStep::with(BusyStepKind::StartAgent, agent, "await_process"))
}
