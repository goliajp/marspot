//! The homes a helper is picked among: those someone is logged in to.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::{HelperAccount, Limit, Pick, Recovery, Want, pick_among};
use crate::plugins::handoff::{self, Agent};

/// Pick an account for a helper of `agent` on `model` (as the agent
/// names it; `None` for its default), and count the helper as placed
/// there until the feed is next written.
///
/// Only among the accounts someone is logged in to: on any other the
/// helper would stop at the login screen.  The refusal, when there is
/// one, names those too, since a login is all they wait for.
pub(in crate::plugins) fn pick_account(agent: Agent, model: Option<&str>, want: Want) -> Pick {
    let all = handoff::profiles(agent);
    let signed_in = handoff::signed_in(agent);
    if signed_in.is_empty() && !all.is_empty() {
        return Pick::NoAccount(logged_out(&all, &signed_in));
    }
    match pick_among(agent, signed_in.clone(), model, want) {
        Pick::NoAccount(mut r) => {
            r.extend(logged_out(&all, &signed_in));
            Pick::NoAccount(r)
        }
        picked => picked,
    }
}

/// Those of `all` that are not in `signed_in`, as accounts that take no
/// work until someone logs in.
fn logged_out(all: &[(u8, PathBuf)], signed_in: &[(u8, PathBuf)]) -> Vec<Recovery> {
    let out = all.iter().filter(|(n, _)| !signed_in.iter().any(|(m, _)| m == n));
    out.map(|(n, _)| Recovery { number: *n, at: None, why: Some("nobody is logged in there: log in first".into()), limit: Limit::Login, credits: false }).collect()
}

pub(in crate::plugins) fn account(agent: Agent, number: u8, dir: PathBuf) -> HelperAccount {
    let var = match agent {
        Agent::Claude => "CLAUDE_CONFIG_DIR",
        Agent::Codex => "CODEX_HOME",
        Agent::Gemini => "GEMINI_CLI_HOME",
        Agent::Kimi => "KIMI_CODE_HOME",
    };
    // gemini's and kimi's number 0 is the default home, which takes no
    // variable; claude and codex list numbered profiles only
    let default = number == 0 && matches!(agent, Agent::Gemini | Agent::Kimi);
    let env = match dir.to_str() {
        Some(d) if !default => vec![(var, d.to_string())],
        _ => Vec::new(),
    };
    HelperAccount { number, dir, env, stop_at: None, held_stop: false, readings: Default::default(), past_stop: None }
}

/// No profile of `agent` exists: its own default home, which is where
/// the user's plain `claude` or `codex` runs.
pub(super) fn default_home(agent: Agent) -> Pick {
    let dir = match agent {
        Agent::Claude => crate::plugins::claudecode::config_dir_or_default(None),
        Agent::Codex => std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(".codex"),
        Agent::Gemini | Agent::Kimi => return Pick::NoAccount(Vec::new()),
    };
    Pick::Account(HelperAccount { number: 0, dir, env: Vec::new(), stop_at: None, held_stop: false, readings: Default::default(), past_stop: None })
}

static GEMINI_NEXT: AtomicUsize = AtomicUsize::new(0);

pub(in crate::plugins) fn take_turns(agent: Agent, homes: &[(u8, PathBuf)]) -> Pick {
    if homes.is_empty() {
        return Pick::NoAccount(Vec::new());
    }
    let i = GEMINI_NEXT.fetch_add(1, Ordering::Relaxed) % homes.len();
    let (n, dir) = homes[i].clone();
    Pick::Account(account(agent, n, dir))
}
