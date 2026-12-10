//! The permission flags marspot passes again when it starts a pane's
//! agent itself.  marspot never starts an agent with fewer permission
//! prompts than its argv asked for: the mode it was started in is
//! carried, or the nearest one that asks.  Leaving a mode out is not
//! the same, the agent would then take the mode its settings name as
//! default, which may ask for fewer prompts than the pane did.  An argv
//! naming no mode carries none.
//!
//! - claude: `--permission-mode <mode>`, the last one before `--`.  Its
//!   auto mode is switched off by the owner's decision and comes back as
//!   default; `--dangerously-skip-permissions` alone is bypassPermissions
//! - codex: `--ask-for-approval <policy>` and `--sandbox <mode>`, each
//!   the strictest that its own flag, `-c` key, a preset or the profile
//!   `--profile` names (`launch_mode_profile.rs`) sets.  The profile is
//!   not carried itself: it is a file of the home the agent ran under,
//!   and another account's home may hold none or another by that name
//! - gemini: `--approval-mode <mode>`, `--yolo` being yolo
//! - kimi: none, its argv cannot be read back
//!
//! Every mode is carried as `flag value` pairs in one spelling, so a
//! start marspot made reads back the same.  The pairs sit last in a
//! row's words.  They follow the latest argv seen in the pane alone:
//! flags given over the control socket keep them, and an argv that
//! names no mode clears them.

use std::path::{Path, PathBuf};

use super::{Agent, allow, kind};

#[path = "launch_mode_profile.rs"]
mod profile;

pub(super) const FLAG: &str = "--permission-mode";
pub(super) const DEFAULT: &str = "default";

const CODEX_APPROVAL: &str = "--ask-for-approval";
const CODEX_SANDBOX: &str = "--sandbox";
const GEMINI_MODE: &str = "--approval-mode";

/// The flags of every carried mode pair.
const FLAGS: [&str; 4] = [FLAG, CODEX_APPROVAL, CODEX_SANDBOX, GEMINI_MODE];

const CLAUDE_MODES: [&str; 6] = ["default", "manual", "plan", "acceptEdits", "dontAsk", "bypassPermissions"];
/// Strictest first.
const APPROVALS: [&str; 4] = ["untrusted", "on-request", "on-failure", "never"];
const SANDBOXES: [&str; 3] = ["read-only", "workspace-write", "danger-full-access"];
const GEMINI_MODES: [&str; 4] = ["plan", "default", "auto_edit", "yolo"];

/// `w` as a flag name and the value written after `=`.
fn split_eq(w: &str) -> (&str, Option<&str>) {
    match w.split_once('=') {
        Some((f, v)) if f.starts_with("--") => (f, Some(v)),
        _ => (w, None),
    }
}

fn pair(flag: &str, value: &str) -> Vec<String> {
    vec![flag.to_string(), value.to_string()]
}

fn claude(words: &[String]) -> Vec<String> {
    let (mut named, mut skip) = (None, false);
    let mut it = words.iter().map(String::as_str);
    while let Some(w) = it.next() {
        if w == "--" {
            break;
        }
        match split_eq(w) {
            (FLAG, inline) => named = inline.or_else(|| it.next()).or(named),
            ("--dangerously-skip-permissions", None) => skip = true,
            // only offers bypass on a key press, the start mode is the same
            ("--allow-dangerously-skip-permissions", _) => {}
            _ => {}
        }
    }
    // a named mode wins over --dangerously-skip-permissions; auto and an
    // unknown name come back as default
    let mode = match named {
        Some(m) if CLAUDE_MODES.contains(&m) => m,
        Some(_) => DEFAULT,
        None if skip => "bypassPermissions",
        None => return Vec::new(),
    };
    pair(FLAG, mode)
}

/// The rank of `v` in `list`, strictest first; an unknown value ranks
/// strictest.
fn rank(list: &[&str], v: &str) -> usize {
    list.iter().position(|x| *x == v).unwrap_or(0)
}

fn codex(words: &[String], profile_of: &dyn Fn(&str) -> profile::Profile) -> Vec<String> {
    // the last of each flag, config key and profile, then every preset given
    let (mut a, mut s, mut ca, mut cs, mut named) = (None, None, None, None, None);
    let mut presets: Vec<(usize, usize)> = Vec::new();
    let mut it = words.iter().map(String::as_str);
    while let Some(w) = it.next() {
        if w == "--" {
            break;
        }
        let (name, inline) = split_eq(w);
        // clap's short flags also take their value joined, `-anever`, `-a=never`
        let (name, inline) = match name {
            n if n.len() > 2 && (n.starts_with("-a") || n.starts_with("-s") || n.starts_with("-p") || n.starts_with("-c")) && !n.starts_with("--") => (&n[..2], Some(n[2..].trim_start_matches('='))),
            n => (n, inline),
        };
        let mut value = || inline.or_else(|| it.next());
        match name {
            "-a" | CODEX_APPROVAL => a = value().map(|v| rank(&APPROVALS, v)).or(a),
            "-s" | CODEX_SANDBOX => s = value().map(|v| rank(&SANDBOXES, v)).or(s),
            "-p" | "--profile" => named = value().or(named),
            "-c" | "--config" => match value().and_then(|kv| kv.split_once('=')) {
                Some((k, v)) if k.trim() == "approval_policy" => ca = Some(rank(&APPROVALS, v.trim().trim_matches(['"', '\'']))),
                Some((k, v)) if k.trim() == "sandbox_mode" => cs = Some(rank(&SANDBOXES, v.trim().trim_matches(['"', '\'']))),
                _ => {}
            },
            "--full-auto" if inline.is_none() => presets.push((1, 1)),
            "--yolo" | "--dangerously-bypass-approvals-and-sandbox" if inline.is_none() => presets.push((3, 2)),
            _ => {}
        }
    }
    // which of a flag, a config key and a preset codex follows when they
    // differ is not ours to tell: the strictest of them never asks less
    let p = named.map(profile_of).unwrap_or_default();
    let approval = a.into_iter().chain(ca).chain(p.approval).chain(presets.iter().map(|p| p.0)).min();
    let sandbox = s.into_iter().chain(cs).chain(p.sandbox).chain(presets.iter().map(|p| p.1)).min();
    let mut out = Vec::new();
    out.extend(approval.map(|i| pair(CODEX_APPROVAL, APPROVALS[i])).unwrap_or_default());
    out.extend(sandbox.map(|i| pair(CODEX_SANDBOX, SANDBOXES[i])).unwrap_or_default());
    out
}

fn gemini(words: &[String]) -> Vec<String> {
    let (mut named, mut yolo) = (None, false);
    let mut it = words.iter().map(String::as_str);
    while let Some(w) = it.next() {
        if w == "--" {
            break;
        }
        match split_eq(w) {
            // an unknown name is no mode marspot can keep: default asks
            (GEMINI_MODE, inline) => named = inline.or_else(|| it.next()).map(|v| GEMINI_MODES.iter().position(|m| *m == v).unwrap_or(1)).or(named),
            ("-y" | "--yolo", None) => yolo = true,
            _ => {}
        }
    }
    match named.into_iter().chain(yolo.then_some(3)).min() {
        Some(i) => pair(GEMINI_MODE, GEMINI_MODES[i]),
        None => Vec::new(),
    }
}

/// The permission pairs of `words`, an `agent`'s argv after its program.
/// A codex profile is read under no home: as one that cannot be read.
pub(super) fn permission(agent: Agent, words: &[String]) -> Vec<String> {
    permission_in(agent, words, &|| None)
}

/// The home a codex ran under from its `CODEX_HOME` as read off the
/// process; None, a home not known, when the read failed.
pub(super) fn codex_home(env: Option<Vec<Option<String>>>) -> Option<PathBuf> {
    crate::plugins::codex::pane::home_from(env?.into_iter().next().flatten())
}

/// [`permission`] for an agent that ran under `home`, asked for only
/// when a codex argv names a profile.
fn permission_in(agent: Agent, words: &[String], home: &dyn Fn() -> Option<PathBuf>) -> Vec<String> {
    match agent {
        Agent::Claude => claude(words),
        Agent::Codex => codex(words, &|name| profile::of(home().as_deref(), name)),
        Agent::Gemini => gemini(words),
        Agent::Kimi => Vec::new(),
    }
}

/// The flags of `words`, an `agent`'s argv, marspot carries: the
/// listed ones (`allow::carried`), then the permission pairs; `home`
/// as for [`permission_in`].
fn carried_in(agent: Agent, words: &[String], home: &dyn Fn() -> Option<PathBuf>) -> Vec<String> {
    let mut kept = allow::carried(kind(agent), words);
    kept.extend(permission_in(agent, words, home));
    kept
}

/// The carried flags of `words`, without the MCP config marspot gives
/// every claude it starts: that one is added again on its own.
pub(crate) fn own_dropped(agent: Agent, words: &[String]) -> Vec<String> {
    own_dropped_in(agent, words, &|| None)
}

/// [`own_dropped`] for an agent that ran under `home`.
pub(crate) fn own_dropped_in(agent: Agent, words: &[String], home: &dyn Fn() -> Option<PathBuf>) -> Vec<String> {
    let mut kept = carried_in(agent, words, home);
    let own = marspot_term::paths::state_root().join("claude-mcp.json");
    let mut i = 0;
    while i + 1 < kept.len() {
        if kept[i] == "--mcp-config" && Path::new(&kept[i + 1]) == own {
            kept.drain(i..i + 2);
        } else {
            i += 2;
        }
    }
    kept
}

/// A row's `words` split into its listed flags and its permission pairs.
pub(super) fn split(words: &[String]) -> (Vec<String>, Vec<String>) {
    let (mut main, mut perm) = (Vec::with_capacity(words.len()), Vec::new());
    for pair in words.chunks(2) {
        if FLAGS.contains(&pair[0].as_str()) {
            perm.extend_from_slice(pair);
        } else {
            main.extend_from_slice(pair);
        }
    }
    (main, perm)
}

/// `main` with the permission pairs `perm` last.
pub(super) fn with(mut main: Vec<String>, perm: Vec<String>) -> Vec<String> {
    main.extend(perm);
    main
}

/// A given row's `given` words after an argv `seen` with none of the
/// listed flags: the given flags stay, the mode is the argv's.
pub(super) fn over_given(given: &[String], seen: &[String]) -> Vec<String> {
    with(split(given).0, split(seen).1)
}

#[cfg(test)]
#[path = "launch_mode_tests.rs"]
mod tests;
