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

use super::{Agent, allow, kind};

const FLAG: &str = "--permission-mode";
const DEFAULT: &str = "default";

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
