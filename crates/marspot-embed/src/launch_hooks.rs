//! marspot's own hooks in the settings file a hosted Claude session is
//! given, beside the host's, and never twice; and the setting that lets
//! messages from sessions of the other permission class in.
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

/// Claude Code holds a message from another session for approval when
/// the sender states another permission class than the receiver, or
/// none while the receiver bypasses prompts; "accept" delivers those
/// without review.  The file written for a hosted session sets it, so a
/// session of either class takes messages from sessions of the other.
pub(crate) const INBOUND_KEY: &str = "crossSessionInbound";
const ACCEPT: &str = "accept";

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
    read_files(m, plan).iter().flat_map(|(_, v)| hooks_in(v)).collect()
}

/// The settings files session `m` reads beside the one written for it,
/// by source, each as JSON: each source's file when there is no
/// `--setting-sources`, or when it names that source; a file missing or
/// not JSON is left out.
fn read_files(m: &Meta, plan: &Plan) -> Vec<(&'static str, Value)> {
    let files = [
        ("user", m.config_dir.join("settings.json")),
        ("project", m.cwd.join(".claude").join("settings.json")),
        ("local", m.cwd.join(".claude").join("settings.local.json")),
    ];
    files
        .into_iter()
        .filter(|(source, _)| reads_source(plan, source))
        .filter_map(|(source, p)| Some((source, marspot_json::parse(&std::fs::read_to_string(p).ok()?).ok()?)))
        .collect()
}

/// The hooks of settings `v`, by event.
fn hooks_in(v: &Value) -> Vec<(String, Vec<Value>)> {
    match v.get("hooks") {
        Some(Value::Obj(events)) => events.iter().map(|(e, l)| (e.clone(), l.arr().to_vec())).collect(),
        _ => Vec::new(),
    }
}

/// Whether the settings session `m` reads beside the one written for
/// it name a value for [`INBOUND_KEY`] of a person's choosing; the file
/// written for the session then leaves the key out.  Any value in the
/// account's `settings.json` counts, since that file outranks it.  In
/// the working directory's `.claude/settings.json` and
/// `.claude/settings.local.json` anything but "accept" counts: Claude
/// Code honours a stricter project value over every other file, and
/// ignores a project's "accept" when another file is stricter, so
/// "accept" there is still written for the session.  A file that cannot
/// be read or is not a JSON object may still hold a value Claude Code
/// honours, so it counts as set; only a missing file is no choice.
pub(crate) fn person_set_inbound(m: &Meta, plan: &Plan) -> bool {
    let files = [
        ("user", m.config_dir.join("settings.json")),
        ("project", m.cwd.join(".claude").join("settings.json")),
        ("local", m.cwd.join(".claude").join("settings.local.json")),
    ];
    files.iter().filter(|(source, _)| reads_source(plan, source)).any(|(source, p)| names_inbound(p, *source == "user"))
}

/// Whether settings file `p` names a value for [`INBOUND_KEY`], an
/// "accept" only when `accept_counts`; see [`person_set_inbound`].
fn names_inbound(p: &Path, accept_counts: bool) -> bool {
    match std::fs::read_to_string(p) {
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        Ok(text) => match marspot_json::parse(&text) {
            Ok(v @ Value::Obj(_)) => v.get(INBOUND_KEY).is_some_and(|x| accept_counts || x.str() != Some(ACCEPT)),
            _ => true,
        },
    }
}

// whether `--setting-sources`, when given, names `source`
fn reads_source(plan: &Plan, source: &str) -> bool {
    let sources = plan.pass.iter().position(|a| a == "--setting-sources").and_then(|i| plan.pass.get(i + 1));
    sources.is_none_or(|s| s.split(',').any(|w| w.trim() == source))
}

/// The settings file's text: the host's hooks, then marspot's two,
/// each left out when the host's hooks or those `read` (what
/// [`read_hooks`] found) already run it for its event, so it does not
/// run twice; and [`INBOUND_KEY`] at "accept" unless `person_set`
/// (what [`person_set_inbound`] found).
pub(crate) fn settings_text(plan: &Plan, read: &[(String, Vec<Value>)], person_set: bool, peer: &Path) -> String {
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
    let mut out = vec![("hooks".to_string(), hooks)];
    if !person_set {
        out.push((INBOUND_KEY.to_string(), Value::from(ACCEPT)));
    }
    Value::Obj(out).to_json()
}
