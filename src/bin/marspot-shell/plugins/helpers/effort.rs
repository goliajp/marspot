//! A helper's effort, and its model and effort as asked, as started and
//! as its agent reports them.
//!
//! A Claude helper always names `--effort`, as it always names
//! `--model`: what was asked, else what its parent pane's claude
//! reports, else the default; never the shared settings file's.  What
//! the helper actually runs at is read from the status-line hook,
//! which claude runs once it is up: the task is on its command line,
//! so the first reading comes after the task was delivered.
//!
//! `effective.after_task_delivered` says which run a reading is of.
//! The task counts as delivered when marspot types the helper's start
//! line, which carries it, into its pane.  true: the hook wrote the
//! reading at or after that, so this run's claude reported it.  false:
//! written before, by an earlier run of the same conversation (a
//! resumed one), and this run has not reported yet.  null: the task has
//! not been delivered.

use std::time::UNIX_EPOCH;

use marspot_peer::control::{AgentKind, ErrorCode, Reject};
use marspot_peer::json::{Value, obj};

use crate::plugins::helpers::table::Helper;
use crate::plugins::claudecode::launch_model;

/// The levels codex's `model_reasoning_effort` takes.
const CODEX_EFFORTS: [&str; 5] = ["minimal", "low", "medium", "high", "xhigh"];

fn bad(why: String) -> Reject {
    Reject::new(ErrorCode::BadRequest, why)
}

/// The effort a Claude helper under pane `parent` starts at, and where
/// it came from.
pub(in crate::plugins::helpers) fn claude(asked: Option<&str>, parent: u64) -> Result<(String, &'static str), Reject> {
    if let Some(e) = asked.map(str::to_ascii_lowercase) {
        if !launch_model::effort_ok(&e) {
            return Err(bad(format!("claude takes the effort low, medium, high, xhigh or max, not {e}")));
        }
        return Ok((e, "asked"));
    }
    if let Some(e) = launch_model::pane_observed(parent).and_then(|(_, e, _)| e) {
        return Ok((e, "pane"));
    }
    Ok((launch_model::DEFAULT_EFFORT.to_string(), "default"))
}

/// The effort a codex helper starts at: the one asked, else the one its
/// mode's `-c model_reasoning_effort=…` names; refused when both are
/// given and differ.  Either is taken in any case and passed on in
/// lowercase, the case codex's levels are spelled in; one that is not
/// a codex level is refused.  None: left to its config.
pub(in crate::plugins::helpers) fn codex(asked: Option<&str>, flagged: Option<String>) -> Result<Option<(String, &'static str)>, Reject> {
    let (asked, flagged) = (asked.map(str::to_ascii_lowercase), flagged.map(|f| f.trim().to_ascii_lowercase()));
    let (e, from) = match (asked, flagged) {
        (Some(a), Some(f)) if a != f => return Err(bad(format!("the effort {a} and the mode's model_reasoning_effort={f} differ: give one"))),
        (Some(a), _) => (a, "asked"),
        (None, Some(f)) => (f, "flags"),
        (None, None) => return Ok(None),
    };
    if !CODEX_EFFORTS.contains(&e.as_str()) {
        return Err(bad(format!("codex takes the effort {}, not {e}", CODEX_EFFORTS.join(", "))));
    }
    Ok(Some((e, from)))
}

/// Refused for an agent or a placement this build does not start at a
/// given effort.
pub(in crate::plugins::helpers) fn supported(agent: AgentKind, contained: bool) -> Result<(), Reject> {
    match (agent, contained) {
        (AgentKind::Claude | AgentKind::Codex, false) => Ok(()),
        (AgentKind::Claude | AgentKind::Codex, true) => Err(bad("an effort is not passed into a container yet: start it on the host, or leave effort out".into())),
        (a, _) => Err(bad(format!("a {} helper takes no effort", a.as_str()))),
    }
}

fn opt(v: &Option<String>) -> Value {
    v.as_deref().map_or(Value::Null, Value::from)
}

fn text(s: &str) -> Value {
    if s.is_empty() { Value::Null } else { s.into() }
}

/// What a claude reports, read now: its model, effort and when the hook
/// wrote them.
pub(in crate::plugins::helpers) type Observed = Option<(Option<String>, Option<String>, u64)>;

pub(in crate::plugins::helpers) fn observed(h: &Helper) -> Observed {
    if h.started.agent != AgentKind::Claude {
        return None;
    }
    let (m, e, at) = launch_model::pane_observed(h.sid)?;
    Some((m, e, at.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64))
}

/// `requested`, `launched`, `effective` and `effective_differs` of
/// helper `h`, given what its agent reports now.
pub(in crate::plugins::helpers) fn report(h: &Helper, seen: Observed) -> Vec<(&'static str, Value)> {
    let c = &h.started.choice;
    let requested = obj([("model", opt(&c.model_asked)), ("effort", opt(&c.effort_asked))]);
    let launched = obj([
        ("model", text(&h.started.model)),
        ("model_from", text(&c.model_from)),
        ("effort", opt(&c.effort)),
        ("effort_from", text(&c.effort_from)),
        ("at_ms", (h.started_ms as i64).into()),
    ]);
    let (effective, differs) = match seen {
        None => (Value::Null, Value::Null),
        Some((model, effort, at)) => {
            // an alias (`opus`) names no id to compare with
            let model_differs = model.as_deref().is_some_and(|m| h.started.model.starts_with("claude-") && m != h.started.model);
            let effort_differs = matches!((&c.effort, &effort), (Some(a), Some(b)) if a != b);
            let after = h.delivered_ms.map_or(Value::Null, |d| Value::from(at >= d));
            let v = obj([
                ("model", opt(&model)),
                ("effort", opt(&effort)),
                ("source", "claude status line".into()),
                ("at_ms", (at as i64).into()),
                ("after_task_delivered", after),
            ]);
            (v, Value::from(model_differs || effort_differs))
        }
    };
    let mut out = vec![("requested", requested), ("launched", launched), ("effective", effective), ("effective_differs", differs)];
    if !c.role.is_empty() {
        out.push(("role", c.role.as_str().into()));
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::plugins::helpers::started::Choice;
    use crate::plugins::helpers::tests::started;
    use super::*;

    /// An asked effort is checked per agent; codex's may come from its
    /// mode's config flag, but not as a second, different value.
    #[test]
    fn helpers_effort_is_checked_per_agent() {
        assert_eq!(claude(Some("max"), 999_999).unwrap(), ("max".to_string(), "asked"));
        assert!(claude(Some("minimal"), 1).is_err(), "codex's level");
        let _state = marspot_term::test_env::sandbox_state_dir();
        assert_eq!(claude(None, 999_999).unwrap(), (launch_model::DEFAULT_EFFORT.to_string(), "default"), "a parent with no claude");
        assert_eq!(codex(Some("minimal"), None).unwrap(), Some(("minimal".to_string(), "asked")));
        assert_eq!(codex(None, Some("high".into())).unwrap(), Some(("high".to_string(), "flags")));
        assert_eq!(codex(Some("high"), Some("high".into())).unwrap(), Some(("high".to_string(), "asked")));
        assert!(codex(Some("low"), Some("high".into())).is_err());
        assert!(codex(Some("max"), None).is_err(), "claude's level");
        assert_eq!(codex(Some("High"), Some("HIGH".into())).unwrap(), Some(("high".to_string(), "asked")), "any case");
        assert_eq!(codex(None, Some("XHigh".into())).unwrap(), Some(("xhigh".to_string(), "flags")));
        assert!(codex(None, Some("turbo".into())).unwrap_err().message.contains("not turbo"), "a flag's level is checked too");
        assert_eq!(claude(Some("MAX"), 999_999).unwrap(), ("max".to_string(), "asked"));
        assert_eq!(codex(None, None).unwrap(), None);
        assert!(supported(AgentKind::Gemini, false).is_err());
        assert!(supported(AgentKind::Claude, true).is_err());
        assert!(supported(AgentKind::Codex, false).is_ok());
    }

    /// requested is null where nothing was asked; effective is null
    /// until the hook reports, then says whether it differs and whether
    /// it came after the task.
    #[test]
    fn helpers_report_says_requested_launched_and_effective() {
        let mut st = started(1, "claude", AgentKind::Claude);
        st.model = "claude-opus-5-5".into();
        st.choice = Choice { model_from: "pane".into(), effort: Some("medium".into()), effort_from: "default".into(), ..Choice::default() };
        let mut h = Helper::new(7, st, 1_000);
        h.delivered_ms = Some(1_500);
        let get = |r: &[(&str, Value)], k: &str| r.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone()).unwrap();
        let r = report(&h, None);
        assert_eq!(get(&r, "requested").get("effort"), Some(&Value::Null));
        assert_eq!(get(&r, "launched").str_at("effort_from"), Some("default"));
        assert_eq!(get(&r, "effective"), Value::Null);
        assert_eq!(get(&r, "effective_differs"), Value::Null);

        let r = report(&h, Some((Some("claude-opus-5-5".into()), Some("medium".into()), 2_000)));
        assert_eq!(get(&r, "effective").str_at("effort"), Some("medium"));
        assert_eq!(get(&r, "effective").get("after_task_delivered"), Some(&Value::Bool(true)));
        assert_eq!(get(&r, "effective_differs"), Value::Bool(false));
        let r = report(&h, Some((Some("claude-opus-5-5".into()), Some("high".into()), 1_200)));
        assert_eq!(get(&r, "effective_differs"), Value::Bool(true));
        assert_eq!(get(&r, "effective").get("after_task_delivered"), Some(&Value::Bool(false)));
        let r = report(&h, Some((Some("claude-fable-5-2".into()), Some("medium".into()), 2_000)));
        assert_eq!(get(&r, "effective_differs"), Value::Bool(true), "another model");
    }
}
