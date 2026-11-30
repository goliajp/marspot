//! The launch flags `pane.keep` and `pane.open` give a pane's agent:
//! checked against the flags marspot carries over, then kept for the
//! pane as given.

use marspot_peer::control::{AgentKind, ErrorCode, OpenArgs, Reject};

use crate::plugins::handoff::{Agent, launch_flags};
use crate::plugins::helpers::allow;

fn agent_of(k: AgentKind) -> Agent {
    match k {
        AgentKind::Claude => Agent::Claude,
        AgentKind::Codex => Agent::Codex,
        AgentKind::Gemini => Agent::Gemini,
        AgentKind::Kimi => Agent::Kimi,
    }
}

/// `words` checked as `agent`'s flags: what is kept of them, without
/// the MCP config marspot adds to every claude it starts itself.
pub(crate) fn checked(agent: Agent, words: &[String]) -> Result<Vec<String>, Reject> {
    let kept = allow::carried_given(launch_flags::kind(agent), words).map_err(|e| Reject::new(ErrorCode::BadRequest, e))?;
    Ok(launch_flags::own_dropped(agent, &kept))
}

/// The flags `a` gives the pane it opens, and the agent they are for:
/// `agent`, else the program its command starts.
pub(crate) fn on_open(a: &OpenArgs) -> Result<Option<(Agent, Vec<String>)>, Reject> {
    if a.flags.is_empty() {
        return Ok(None);
    }
    let first = a.command.as_deref().and_then(|c| c.split_whitespace().next());
    let named = first.and_then(AgentKind::parse);
    let agent = a.agent.or(named).map(agent_of).ok_or_else(|| {
        Reject::new(ErrorCode::BadRequest, "`flags` are for an agent: say which with `agent`, or start it with `command`")
    })?;
    Ok(Some((agent, checked(agent, &a.flags)?)))
}

/// Keep the flags [`on_open`] checked for pane `sid`.
pub(crate) fn opened(sid: u64, flags: Option<(Agent, Vec<String>)>) {
    if let Some((agent, words)) = flags {
        launch_flags::give(sid, agent, words);
    }
}
