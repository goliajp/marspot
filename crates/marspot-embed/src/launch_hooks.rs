//! marspot's own hooks in the settings file a hosted Claude session is
//! given, beside the host's, and never twice.

use std::path::Path;

use marspot_json::{Value, obj};

use crate::launch_args::{Plan, quote};
use crate::meta::Meta;

/// Whether an entry of a hooks list runs `marspot-peer claude-hook`,
/// whichever `marspot-peer` it names.
fn runs_ours(entry: &Value) -> bool {
    let hooks = entry.get("hooks").map_or(&[][..], Value::arr);
    hooks.iter().filter_map(|h| h.str_at("command")).any(|c| c.contains("marspot-peer") && c.contains("claude-hook"))
}

/// The hooks of the account's own settings, when the session reads
/// them: no `--setting-sources`, or one that names `user`.
pub(crate) fn account_hooks(m: &Meta, plan: &Plan) -> Vec<(String, Vec<Value>)> {
    let sources = plan.pass.iter().position(|a| a == "--setting-sources").and_then(|i| plan.pass.get(i + 1));
    if sources.is_some_and(|s| !s.split(',').any(|w| w.trim() == "user")) {
        return Vec::new();
    }
    let Ok(text) = std::fs::read_to_string(m.config_dir.join("settings.json")) else { return Vec::new() };
    let Ok(v) = marspot_json::parse(&text) else { return Vec::new() };
    match v.get("hooks") {
        Some(Value::Obj(events)) => events.iter().map(|(e, l)| (e.clone(), l.arr().to_vec())).collect(),
        _ => Vec::new(),
    }
}

/// The settings file's text: the host's hooks, then marspot's two,
/// each left out when the host's hooks or the account's settings
/// already run it, so it does not run twice.
pub(crate) fn settings_text(plan: &Plan, account: &[(String, Vec<Value>)], peer: &Path) -> String {
    let mut hooks = plan.hooks.clone();
    let command = format!("{} claude-hook", quote(&peer.to_string_lossy()));
    for (event, tool) in [("PreToolUse", "SendMessage"), ("PostToolUse", "ListAgents")] {
        let ran = |list: &[(String, Vec<Value>)]| {
            list.iter().filter(|(e, _)| e == event).flat_map(|(_, l)| l).any(|x| x.str_at("matcher") == Some(tool) && runs_ours(x))
        };
        if ran(&hooks) || ran(account) {
            continue;
        }
        let entry = obj([
            ("matcher", Value::from(tool)),
            ("hooks", Value::Arr(vec![obj([("type", Value::from("command")), ("command", Value::from(command.as_str()))])])),
        ]);
        match hooks.iter_mut().find(|(e, _)| e == event) {
            Some((_, list)) => list.push(entry),
            None => hooks.push((event.to_string(), vec![entry])),
        }
    }
    let hooks = Value::Obj(hooks.into_iter().map(|(e, l)| (e, Value::Arr(l))).collect());
    obj([("hooks", hooks)]).to_json()
}
