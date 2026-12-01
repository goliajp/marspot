//! marspot's own hooks in the settings file a hosted Claude session is
//! given, beside the host's, and never twice.
//!
//! A hook of marspot's is told by its command (`marspot-peer
//! claude-hook`, whichever `marspot-peer`), whatever its matcher: one
//! already in the host's hooks or in a settings file the session reads
//! for that event is the one that runs.  Read for this: the account's
//! `settings.json`, and `.claude/settings.json` and
//! `.claude/settings.local.json` in the session's working directory, as
//! `--setting-sources` admits them.  Not read: managed policy settings,
//! and settings Claude Code may take from a directory above the working
//! one; a hook of marspot's in one of those runs twice.

use std::path::Path;

use marspot_json::{Value, obj};

use crate::launch_args::{Plan, quote};
use crate::meta::Meta;

/// Whether an entry of a hooks list runs `marspot-peer claude-hook`,
/// whichever `marspot-peer` it names, whatever its matcher.
fn runs_ours(entry: &Value) -> bool {
    let hooks = entry.get("hooks").map_or(&[][..], Value::arr);
    hooks.iter().filter_map(|h| h.str_at("command")).any(|c| c.contains("marspot-peer") && c.contains("claude-hook"))
}

/// The hooks of the settings files session `m` reads beside the one
/// written for it, by event: each source's file when there is no
/// `--setting-sources`, or when it names that source.
pub(crate) fn read_hooks(m: &Meta, plan: &Plan) -> Vec<(String, Vec<Value>)> {
    let sources = plan.pass.iter().position(|a| a == "--setting-sources").and_then(|i| plan.pass.get(i + 1));
    let reads = |source: &str| sources.is_none_or(|s| s.split(',').any(|w| w.trim() == source));
    let files = [
        ("user", m.config_dir.join("settings.json")),
        ("project", m.cwd.join(".claude").join("settings.json")),
        ("local", m.cwd.join(".claude").join("settings.local.json")),
    ];
    files.iter().filter(|(source, _)| reads(source)).flat_map(|(_, p)| hooks_in(p)).collect()
}

/// The hooks of settings file `p`, by event; none when it is missing or
/// not JSON.
fn hooks_in(p: &Path) -> Vec<(String, Vec<Value>)> {
    let Ok(text) = std::fs::read_to_string(p) else { return Vec::new() };
    let Ok(v) = marspot_json::parse(&text) else { return Vec::new() };
    match v.get("hooks") {
        Some(Value::Obj(events)) => events.iter().map(|(e, l)| (e.clone(), l.arr().to_vec())).collect(),
        _ => Vec::new(),
    }
}

/// The settings file's text: the host's hooks, then marspot's two,
/// each left out when the host's hooks or those `read` (what
/// [`read_hooks`] found) already run it for its event, so it does not
/// run twice.
pub(crate) fn settings_text(plan: &Plan, read: &[(String, Vec<Value>)], peer: &Path) -> String {
    let mut hooks = plan.hooks.clone();
    let command = format!("{} claude-hook", quote(&peer.to_string_lossy()));
    for (event, tool) in [("PreToolUse", "SendMessage"), ("PostToolUse", "ListAgents")] {
        let ran = |list: &[(String, Vec<Value>)]| list.iter().filter(|(e, _)| e == event).flat_map(|(_, l)| l).any(runs_ours);
        if ran(&hooks) || ran(read) {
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
