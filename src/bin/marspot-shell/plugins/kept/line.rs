//! The line the keeper types to start a kept pane's agent, and how its
//! agent is told from other programs.

use std::path::Path;
use std::time::{Duration, SystemTime};

use marspot_proc::ProcRow;
use marspot_term::kept_panes::Kept;

use super::trust;
use crate::plugins::cold_restore as cold;
use crate::plugins::{LogLevel, PluginHost};
use crate::plugins::handoff::launch_line::{self, Launch, Resume};
use crate::plugins::handoff::{self, Agent};
use crate::plugins::pty_op;
use crate::plugins::usage::for_helpers::{self, HELPER_HOURS, Pick, Want};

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
    pub(super) fn submit(&mut self, host: &dyn PluginHost, k: &Kept, sid: u64, op: Option<pty_op::PtyOp>) {
        let Some(op) = op else {
            host.log(LogLevel::Warn, "no_line", &format!("pane {sid}: {} cannot be started (no account, or a line that cannot be quoted)", k.agent));
            return;
        };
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

/// Type `k`'s agent at the pane's idle shell, on its account and model.
/// On the keeper's thread: choosing the account may wait on a lock.
pub(super) fn start_op(k: &Kept, sid: u64, shell: marspot_proc::ProcId) -> Option<pty_op::PtyOp> {
    let agent = agent_of(&k.agent)?;
    let home = match k.profile {
        // kept before its login was gone: started only once one is back
        Some(n) => match handoff::named(agent, n) {
            Ok(home) => home,
            Err(why) => {
                marspot::lx_warn!("kept.account_not_usable", &format!("pane {sid}: {why}"));
                return None;
            }
        },
        None => match for_helpers::pick_account(agent, k.model.as_deref(), Want::new(HELPER_HOURS, k.model.is_some())) {
            Pick::Account(a) => a.dir,
            Pick::NoAccount(_) => return None,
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
                return Some(crate::plugins::kimi::refused_op("kept.keep_open", card, &k.agent, why));
            }
        },
        _ => command()?,
    };
    let line = command.in_dir(Some(k.cwd.clone())).to_bytes()?;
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
