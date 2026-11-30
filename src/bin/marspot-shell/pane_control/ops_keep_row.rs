//! The row a `pane.keep` writes: what it gives, over what the pane was
//! kept with before.  A field it does not give stays as it was; one it
//! gives as none is cleared.  What the pane is now (its name, code,
//! directory and where it is shown) is taken afresh.

use marspot_peer::control::KeepArgs;
use marspot_term::kept_panes::{Extra, Kept};

/// Pane `sid` as it is now.
pub(super) struct Now {
    pub sid: u64,
    pub name: Option<String>,
    pub cwd: String,
    pub code: Option<u16>,
    /// In no window: a shadow pane, under `parent`.
    pub shadow: bool,
    pub parent: Option<u64>,
    /// The pane that asked; None from outside the panes.
    pub caller: Option<u64>,
}

/// `agent`: the agent decided on (given, running, or kept before).
/// An account and a model belong to one agent: kept for another agent
/// before, they are not carried over unless given again.
pub(super) fn merged(old: Option<&Kept>, now: Now, agent: String, a: &KeepArgs) -> Kept {
    let same = old.filter(|k| k.agent == agent);
    let profile = match a.profile {
        None => same.and_then(|k| k.profile),
        Some(p) => p,
    };
    let model = match &a.model {
        None => same.and_then(|k| k.model.clone()),
        Some(m) => m.clone(),
    };
    let trust_dir = a.trust_dir.unwrap_or_else(|| old.is_some_and(|k| k.extra.trust_dir));
    // a pane kept from within itself has nobody else to tell
    let starter = now.caller.filter(|c| *c != now.sid).or_else(|| old.and_then(|k| k.extra.starter));
    let extra = Extra { code: now.code, shadow: now.shadow, parent: now.parent.filter(|_| now.shadow), trust_dir, starter };
    Kept { name: now.name, cwd: now.cwd, agent, profile, model, sid: Some(now.sid), extra }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> Now {
        Now { sid: 7, name: Some("cto".into()), cwd: "/w/cto".into(), code: Some(4321), shadow: true, parent: Some(3), caller: Some(3) }
    }

    fn args() -> KeepArgs {
        KeepArgs { target: "cto".into(), off: false, agent: None, profile: None, model: None, flags: None, trust_dir: None }
    }

    #[test]
    fn pane_control_a_keep_again_changes_only_what_it_gives() {
        let first = merged(None, now(), "claude".into(), &KeepArgs { profile: Some(Some(2)), model: Some(Some("claude-fable-5-2".into())), trust_dir: Some(true), ..args() });
        assert_eq!((first.profile, first.model.as_deref()), (Some(2), Some("claude-fable-5-2")));
        assert_eq!(first.extra, Extra { code: Some(4321), shadow: true, parent: Some(3), trust_dir: true, starter: Some(3) });
        // again without --profile, --model or --trust-dir: all stay
        let again = merged(Some(&first), Now { caller: None, ..now() }, "claude".into(), &args());
        assert_eq!((again.profile, again.model.as_deref(), again.extra.trust_dir), (Some(2), Some("claude-fable-5-2"), true));
        assert_eq!(again.extra.starter, Some(3), "an external keep leaves the starter as it was");
        // cleared only when asked
        let cleared = merged(Some(&again), now(), "claude".into(), &KeepArgs { profile: Some(None), model: Some(None), trust_dir: Some(false), ..args() });
        assert_eq!((cleared.profile, cleared.model, cleared.extra.trust_dir), (None, None, false));
    }

    #[test]
    fn pane_control_a_keep_again_for_another_agent_drops_the_old_account_and_model() {
        let first = merged(None, now(), "claude".into(), &KeepArgs { profile: Some(Some(2)), model: Some(Some("claude-fable-5-2".into())), ..args() });
        let codex = merged(Some(&first), now(), "codex".into(), &args());
        assert_eq!((codex.agent.as_str(), codex.profile, codex.model), ("codex", None, None), "claude's P2 and model are not codex's");
        let given = merged(Some(&first), now(), "codex".into(), &KeepArgs { profile: Some(Some(3)), model: Some(Some("gpt-6".into())), ..args() });
        assert_eq!((given.profile, given.model.as_deref()), (Some(3), Some("gpt-6")), "given again: taken");
        let same = merged(Some(&first), now(), "claude".into(), &args());
        assert_eq!(same.profile, Some(2), "the same agent keeps its account");
    }

    #[test]
    fn pane_control_a_keep_takes_the_pane_as_it_is_now() {
        let first = merged(None, now(), "claude".into(), &args());
        let moved = Now { name: Some("chief".into()), cwd: "/w/chief".into(), code: Some(1111), shadow: false, parent: Some(3), caller: Some(7), ..now() };
        let again = merged(Some(&first), moved, "claude".into(), &args());
        assert_eq!((again.name.as_deref(), again.cwd.as_str()), (Some("chief"), "/w/chief"));
        assert_eq!(again.extra, Extra { code: Some(1111), shadow: false, parent: None, trust_dir: false, starter: Some(3) }, "a pane in a window has no parent to go back under; kept from within itself, the starter stays");
    }
}
