//! `marspot-peer pane keep`: the words of a `pane.keep` request.

use super::cli_args::{Args, Stop};
use super::{AgentKind, KeepArgs, Op};

pub(super) fn op(a: &Args) -> Result<Op, Stop> {
    let [target] = &a.pos[..] else { return Err(Stop::Usage(String::new())) };
    let agent = a.value("--agent").map(|s| AgentKind::parse(&s).ok_or_else(|| format!("{s:?}: the agent is one of claude, codex, gemini, kimi"))).transpose()?;
    let profile = super::cli::number::<u8>(a.value("--profile"), "--profile")?;
    let model = a.value("--model");
    if model.as_deref().is_some_and(|m| !marspot_term::kept_panes::model_ok(m)) {
        return Err("--model: one word of letters, digits and - . _ / [ ]".into());
    }
    // the agent's own flags after `--`
    let flags = a.tail.clone();
    if let Some(f) = &flags {
        super::request::flags_ok(f)?;
    }
    let off = a.flag("--off");
    if off && (agent.is_some() || profile.is_some() || model.is_some() || flags.is_some()) {
        return Err("--off takes no --agent, --model, --profile or flags".into());
    }
    Ok(Op::Keep(KeepArgs { target: target.clone(), off, agent, profile, model, flags }))
}
