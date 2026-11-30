//! The line the keeper types to start a kept pane's agent, and how its
//! agent is told from other programs.

use std::path::Path;
use std::time::{Duration, SystemTime};

use marspot::pidtree::ProcRow;
use marspot_term::kept_panes::Kept;

use crate::plugins::cold_restore as cold;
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

/// Type `k`'s agent at the pane's idle shell, on its account and model.
pub(super) fn start_op(k: &Kept, sid: u64, shell: marspot::pidtree::ProcId) -> Option<pty_op::PtyOp> {
    let agent = agent_of(&k.agent)?;
    let home = match k.profile {
        Some(n) => handoff::profiles(agent).into_iter().find(|(p, _)| *p == n)?.1,
        None => match for_helpers::pick_account(agent, k.model.as_deref(), Want::new(HELPER_HOURS, k.model.is_some())) {
            Pick::Account(a) => a.dir,
            Pick::NoAccount(_) => return None,
        },
    };
    let model = k.model.clone().or_else(|| launch_line::model_for(agent, &home, Resume::New, None));
    let flags = handoff::launch_flags::for_pane(k.sid.unwrap_or(sid), sid, agent, Some(&k.cwd));
    let words = flags.words();
    let launch = Launch { resume: Resume::New, model: model.as_deref(), flags: &words };
    let line = launch_line::agent_command(agent, Path::new(&home), &launch)?.in_dir(Some(k.cwd.clone())).to_bytes()?;
    let (pid, from, looks) = (shell.pid, cold::started(shell), looks_like(agent));
    Some(flags.op(
        pty_op::PtyOp::new("kept.keep_open")
            .step(pty_op::Step::stop_if_process(pid, looks))
            .step(pty_op::Step::await_shell(pid).timeout(Duration::from_secs(5)))
            .step(pty_op::Step::stop_if_process(pid, looks))
            .step(pty_op::Step::untouched(from, SystemTime::now() + Duration::from_secs(60)))
            .step(pty_op::Step::send(line).named("start").at_shell(pid))
            .step(pty_op::Step::await_process(pid, looks).timeout(Duration::from_secs(30))),
    ))
}
