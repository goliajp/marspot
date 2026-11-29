//! `pane.name`: give a pane a name of its own, or take it away;
//! `pane.keep`: keep a pane open with its agent running.

use super::{Args, Op, Reject, bad};

/// `pane.open`.
#[derive(Clone, Debug, PartialEq)]
pub struct OpenArgs {
    pub cwd: Option<String>,
    pub shadow: bool,
    /// In a new window of its own, with no parent.
    pub new_window: bool,
    pub parent: Option<String>,
    pub cols: u16,
    pub rows: u16,
    pub command: Option<String>,
    /// The name it is given as it opens.
    pub name: Option<String>,
}

/// `name` checked as a pane name.
pub(super) fn checked(name: String) -> Result<String, Reject> {
    marspot_term::pane_names::check(&name).map_err(bad)?;
    Ok(name)
}

pub(super) fn name(a: &Args) -> Result<Op, Reject> {
    let target = a.target()?;
    let name = match a.str("name")? {
        None => return Err(bad("`name` is required: the pane's new name, or \"\" to name it by its directory again")),
        Some(n) if n.is_empty() => None,
        Some(n) => Some(checked(n)?),
    };
    Ok(Op::Name { target, name })
}

/// `pane.keep`: keep `target` open, with its agent running, or no
/// longer (`off`).
#[derive(Clone, Debug, PartialEq)]
pub struct KeepArgs {
    pub target: String,
    pub off: bool,
    /// None: the agent the pane runs now.
    pub agent: Option<super::AgentKind>,
    /// None: picked as for a helper.
    pub profile: Option<u8>,
    pub model: Option<String>,
}

pub(super) fn keep(a: &Args) -> Result<Op, Reject> {
    let agent = match a.str("agent")? {
        None => None,
        Some(s) => Some(super::AgentKind::parse(&s).ok_or_else(|| bad("`agent` is one of claude, codex, gemini, kimi"))?),
    };
    let profile = match a.uint("profile")? {
        None => None,
        Some(n @ 0..=255) => Some(n as u8),
        Some(_) => return Err(bad("`profile` is an account number from 0 to 255")),
    };
    let model = a.str("model")?.filter(|m| !m.is_empty());
    if model.as_deref().is_some_and(|m| !marspot_term::kept_panes::model_ok(m)) {
        return Err(bad("`model` is one word of letters, digits and - . _ / [ ]"));
    }
    let off = a.bool("off", false)?;
    if off && (agent.is_some() || profile.is_some() || model.is_some()) {
        return Err(bad("`off` takes no agent, profile or model"));
    }
    Ok(Op::Keep(KeepArgs { target: a.target()?, off, agent, profile, model }))
}

pub(super) fn keep_json(k: &KeepArgs) -> Vec<(String, crate::json::Value)> {
    let mut v = vec![("target".to_string(), k.target.as_str().into()), ("off".to_string(), k.off.into())];
    if let Some(a) = k.agent {
        v.push(("agent".into(), a.as_str().into()));
    }
    if let Some(p) = k.profile {
        v.push(("profile".into(), i64::from(p).into()));
    }
    if let Some(m) = &k.model {
        v.push(("model".into(), m.as_str().into()));
    }
    v
}
