//! `marspot-peer pane keep`: the words of a `pane.keep` request.

use super::cli_args::{Args, Stop};
use super::request::NONE;
use super::{AgentKind, KeepArgs, Op};

pub(super) fn op(a: &Args) -> Result<Op, Stop> {
    let [target] = &a.pos[..] else { return Err(Stop::Usage(String::new())) };
    let agent = a.value("--agent").map(|s| AgentKind::parse(&s).ok_or_else(|| format!("{s:?}: the agent is one of claude, codex, gemini, kimi"))).transpose()?;
    // `none` clears what was kept; a field not given stays as kept
    let profile = match a.value("--profile") {
        Some(p) if p == NONE => Some(None),
        p => super::cli::number::<u8>(p, "--profile")?.map(Some),
    };
    let model = a.value("--model").map(|m| (m != NONE).then_some(m));
    if model.as_ref().is_some_and(|m| m.as_deref().is_some_and(|m| !marspot_term::kept_panes::model_ok(m))) {
        return Err("--model: one word of letters, digits and - . _ / [ ], or none".into());
    }
    // the agent's own flags after `--`; `--flags none` keeps none
    let flags = match a.value("--flags") {
        Some(f) if f == NONE && a.tail.is_none() => Some(Vec::new()),
        Some(_) => return Err("--flags takes only `none`: the flags themselves go after --".into()),
        None => a.tail.clone(),
    };
    if let Some(f) = &flags {
        super::request::flags_ok(f)?;
    }
    let trust_dir = match (a.flag("--trust-dir"), a.flag("--no-trust-dir")) {
        (true, true) => return Err("--trust-dir and --no-trust-dir together".into()),
        (true, false) => Some(true),
        (false, true) => Some(false),
        (false, false) => None,
    };
    let off = a.flag("--off");
    if off && (agent.is_some() || profile.is_some() || model.is_some() || flags.is_some() || trust_dir.is_some()) {
        return Err("--off takes no --agent, --model, --profile, --trust-dir or flags".into());
    }
    Ok(Op::Keep(KeepArgs { target: target.clone(), off, agent, profile, model, flags, trust_dir }))
}
