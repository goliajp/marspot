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
    /// The agent `flags` are for: the one marspot starts in this pane
    /// again (an account switch, a restore) gets them.  None with flags:
    /// the agent `command` starts.
    pub agent: Option<super::AgentKind>,
    pub flags: Vec<String>,
    /// Answer claude's folder trust dialog once, for exactly `cwd`, when
    /// the agent started in this pane asks it.
    pub trust_dir: bool,
}

/// The word that clears a field of a kept pane (`profile`, `model`).
pub const NONE: &str = "none";

/// Most words of a pane's launch flags.
pub const MAX_FLAG_WORDS: usize = 32;
/// Longest one of them: a whole appended system prompt fits.
pub const MAX_FLAG_BYTES: usize = 16 * 1024;

/// `flags`: an array of words, each taken whole (a prompt of several
/// lines is one word).  The shell decides which flags are allowed.
pub(super) fn flags(a: &Args) -> Result<Option<Vec<String>>, Reject> {
    let Some(v) = a.0.get("flags").filter(|v| !matches!(v, crate::json::Value::Null)) else { return Ok(None) };
    let words: Vec<String> = v.arr().iter().filter_map(crate::json::Value::str).map(String::from).collect();
    if !matches!(v, crate::json::Value::Arr(_)) || words.len() != v.arr().len() {
        return Err(bad("`flags` is an array of strings: the agent's flags and their values, one word each"));
    }
    flags_ok(&words).map_err(bad)?;
    Ok(Some(words))
}

/// Whether `words` can be a pane's launch flags; the reason when not.
pub fn flags_ok(words: &[String]) -> Result<(), String> {
    if words.len() > MAX_FLAG_WORDS {
        return Err(format!("at most {MAX_FLAG_WORDS} words of flags"));
    }
    // an argv word cannot hold a NUL
    if words.iter().any(|w| w.is_empty() || w.len() > MAX_FLAG_BYTES || w.contains('\0')) {
        return Err(format!("each flag word is 1 to {MAX_FLAG_BYTES} bytes, with no NUL"));
    }
    Ok(())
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
    /// None: as kept before (picked as for a helper when it never was);
    /// Some(None): cleared, picked as for a helper.
    pub profile: Option<Option<u8>>,
    /// None: as kept before (`model` left out); Some(None): cleared
    /// (`"model":"none"`).  An empty string is refused.
    pub model: Option<Option<String>>,
    /// The flags its agent is started with when the pane is opened
    /// again; None: those it runs with now; empty: none.
    pub flags: Option<Vec<String>>,
    /// Whether claude's folder trust dialog is answered for its directory;
    /// None: as kept before.
    pub trust_dir: Option<bool>,
}

pub(super) fn agent(a: &Args) -> Result<Option<super::AgentKind>, Reject> {
    match a.str("agent")? {
        None => Ok(None),
        Some(s) => Ok(Some(super::AgentKind::parse(&s).ok_or_else(|| bad("`agent` is one of claude, codex, gemini, kimi"))?)),
    }
}

pub(super) fn keep(a: &Args) -> Result<Op, Reject> {
    let agent = agent(a)?;
    let profile = match a.0.get("profile") {
        Some(crate::json::Value::Str(s)) if s == NONE => Some(None),
        _ => match a.uint("profile").map_err(|_| bad("`profile` is an account number from 0 to 255, or \"none\""))? {
            None => None,
            Some(n @ 0..=255) => Some(Some(n as u8)),
            Some(_) => return Err(bad("`profile` is an account number from 0 to 255, or \"none\"")),
        },
    };
    // an empty model once meant cleared; a caller still sending it is told
    // the word that clears now instead of having it read as not given
    let model = a.str("model")?.map(|m| (m != NONE).then_some(m));
    if model.as_ref().is_some_and(|m| m.as_deref() == Some("")) {
        return Err(bad("`model` is empty: leave it out to keep the model as kept before, or give \"none\" to clear it"));
    }
    if model.as_ref().is_some_and(|m| m.as_deref().is_some_and(|m| !marspot_term::kept_panes::model_ok(m))) {
        return Err(bad("`model` is one word of letters, digits and - . _ / [ ], or \"none\""));
    }
    let off = a.bool("off", false)?;
    let flags = flags(a)?;
    let trust_dir = match a.0.get("trust_dir") {
        None | Some(crate::json::Value::Null) => None,
        _ => Some(a.bool("trust_dir", false)?),
    };
    if off && (agent.is_some() || profile.is_some() || model.is_some() || flags.is_some() || trust_dir.is_some()) {
        return Err(bad("`off` takes no agent, profile, model, flags or trust_dir"));
    }
    Ok(Op::Keep(KeepArgs { target: a.target()?, off, agent, profile, model, flags, trust_dir }))
}

pub(super) fn keep_json(k: &KeepArgs) -> Vec<(String, crate::json::Value)> {
    let mut v = vec![("target".to_string(), k.target.as_str().into()), ("off".to_string(), k.off.into())];
    if let Some(a) = k.agent {
        v.push(("agent".into(), a.as_str().into()));
    }
    match k.profile {
        Some(Some(p)) => v.push(("profile".into(), i64::from(p).into())),
        Some(None) => v.push(("profile".into(), NONE.into())),
        None => {}
    }
    if let Some(m) = &k.model {
        v.push(("model".into(), m.as_deref().unwrap_or(NONE).into()));
    }
    if let Some(f) = &k.flags {
        v.push(("flags".into(), flags_json(f)));
    }
    if let Some(t) = k.trust_dir {
        v.push(("trust_dir".into(), t.into()));
    }
    v
}

pub(super) fn flags_json(words: &[String]) -> crate::json::Value {
    crate::json::Value::Arr(words.iter().map(|w| w.as_str().into()).collect())
}
