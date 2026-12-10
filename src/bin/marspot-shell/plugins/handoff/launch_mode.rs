//! The one permission flag marspot passes again when it starts a pane's
//! claude itself: `--permission-mode default`, for a claude that was
//! started with `--permission-mode auto` or `--permission-mode default`.
//!
//! claude's auto permission mode is switched off by the owner's
//! decision, so a pane started in it comes back asking.  Leaving the
//! flag out is not the same: claude would then take the mode its
//! settings name as default, which may ask for fewer prompts than the
//! pane did.  An argv naming default carries it too, so a pane marspot
//! started that way keeps it across the next start.  No other mode is
//! ever carried.
//!
//! The pair sits last in a row's words.  It follows the latest argv
//! seen in the pane alone: flags given over the control socket keep it,
//! and an argv that names no mode, or another one, clears it.

use std::path::Path;

use super::{Agent, allow, kind};

pub(super) const FLAG: &str = "--permission-mode";
pub(super) const DEFAULT: &str = "default";

/// The mode the last `--permission-mode` of `words` names, before `--`.
fn named(words: &[String]) -> Option<&str> {
    let mut mode = None;
    let mut it = words.iter().map(String::as_str);
    while let Some(w) = it.next() {
        if w == "--" {
            break;
        }
        if w == FLAG {
            mode = it.next();
        } else if let Some(v) = w.strip_prefix(FLAG).and_then(|r| r.strip_prefix('=')) {
            mode = Some(v);
        }
    }
    mode
}

/// The flags of `words`, an `agent`'s argv, marspot carries: the
/// listed ones (`allow::carried`), then `--permission-mode default` for
/// a claude whose argv names auto or default.
pub(crate) fn carried(agent: Agent, words: &[String]) -> Vec<String> {
    let mut kept = allow::carried(kind(agent), words);
    if agent == Agent::Claude && matches!(named(words), Some("auto" | DEFAULT)) {
        kept.extend([FLAG.to_string(), DEFAULT.to_string()]);
    }
    kept
}

/// The carried flags of `words`, without the MCP config marspot gives
/// every claude it starts: that one is added again on its own.
pub(crate) fn own_dropped(agent: Agent, words: &[String]) -> Vec<String> {
    let mut kept = carried(agent, words);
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

/// A row's `words` split into its listed flags and whether it holds the
/// mode pair.
pub(super) fn split(words: &[String]) -> (Vec<String>, bool) {
    let mut main = Vec::with_capacity(words.len());
    let mut mode = false;
    for pair in words.chunks(2) {
        if pair == [FLAG, DEFAULT] {
            mode = true;
        } else {
            main.extend_from_slice(pair);
        }
    }
    (main, mode)
}

/// `main` with the mode pair last when `mode`.
pub(super) fn with(mut main: Vec<String>, mode: bool) -> Vec<String> {
    if mode {
        main.extend([FLAG.to_string(), DEFAULT.to_string()]);
    }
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
