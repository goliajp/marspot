//! The accounts of each agent, and the menu rows that offer them.

use std::path::{Path, PathBuf};

use marspot_term::agent::AgentKind;

use super::tags::{handoff_tag, profile_tag};
use super::transcript::Agent;
use crate::plugins::{claudecode, gemini, kimi};
use marspot::ui::strings::{self, Arg};

/// An agent's account profiles: number and directory.  gemini or kimi
/// with no numbered profile has its default home, as number 0.
pub fn profiles(a: Agent) -> Vec<(u8, PathBuf)> {
    std::env::var_os("HOME").map(|h| profiles_in(a, Path::new(&h))).unwrap_or_default()
}

/// [`profiles`] of the user whose home is `home`.
pub fn profiles_in(a: Agent, home: &Path) -> Vec<(u8, PathBuf)> {
    match a {
        Agent::Claude => claudecode::discover_profiles_in(home).into_iter().map(|n| (n, claudecode::profile_dir(home, n))).collect(),
        Agent::Codex => AgentKind::Codex.profile_dirs(home),
        Agent::Gemini => gemini::handoff_homes_in(home),
        Agent::Kimi => kimi::handoff_homes_in(home),
    }
}

/// The profiles of `a` someone is logged in to.  Whatever offers or
/// picks an account takes it from here: an agent started on any other
/// stops at its login screen.  Read again at every call, so a profile
/// counts from the moment its login is written.  Claude's addresses
/// come from the cache the scan reads too: a menu opened stats each
/// profile and reads only a config that changed.
pub fn signed_in(a: Agent) -> Vec<(u8, PathBuf)> {
    if a == Agent::Claude {
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return Vec::new() };
        return claudecode::logins().into_iter().filter(|(_, who)| who.is_some()).map(|(n, _)| (n, claudecode::profile_dir(&home, n))).collect();
    }
    let who = crate::plugins::usage::login_read::signed_in::who;
    profiles(a).into_iter().filter(|(_, home)| who(a, home).is_some()).collect()
}

/// `a`'s profile `n`, asked for by its number, and its home; else why
/// it cannot be used: there is no such profile, or nobody is logged in
/// to it, and an agent started there would stop at its login screen.
/// Read again at every call, like [`signed_in`].
pub fn named(a: Agent, n: u8) -> Result<PathBuf, String> {
    let key = a.key();
    let Some((_, home)) = profiles(a).into_iter().find(|(p, _)| *p == n) else {
        return Err(format!("{key} has no account P{n} on this machine"));
    };
    if crate::plugins::usage::login_read::signed_in::who(a, &home).is_some() {
        return Ok(home);
    }
    let label = if n == 0 { "default".to_string() } else { format!("P{n}") };
    Err(format!("{key} {label} is not logged in: log in first with `{}`, then ask again", login_command(a, &home)))
}

/// The command that starts `a` on the account at `home`, where its login is made.
fn login_command(a: Agent, home: &Path) -> String {
    let (var, cmd) = match a {
        Agent::Claude => ("CLAUDE_CONFIG_DIR", "claude"),
        Agent::Codex => ("CODEX_HOME", "codex login"),
        Agent::Gemini => ("GEMINI_CLI_HOME", "gemini"),
        Agent::Kimi => ("KIMI_CODE_HOME", "kimi"),
    };
    format!("{var}={} {cmd}", home.display())
}

/// The numbers of [`signed_in`] with `own`, the one a pane is on, in order.
pub fn signed_in_with(a: Agent, own: Option<u8>) -> Vec<u8> {
    let mut n: Vec<u8> = signed_in(a).into_iter().map(|(n, _)| n).chain(own).collect();
    marspot_sort::all(&mut n);
    n.dedup();
    n
}

/// The numbered profiles of `a` a pane on `current` offers to switch
/// among, its own with them, marked as the one it is on.
pub fn own_rows(a: Agent, current: Option<u8>) -> Vec<marspot::shell_proto::PaneBadgeMenuItem> {
    signed_in_with(a, current)
        .into_iter()
        .filter(|n| *n != 0)
        .map(|n| marspot::shell_proto::PaneBadgeMenuItem {
            // the number, not the row: a profile made between the menu
            // and the click cannot shift what is picked
            tag: profile_tag(a, n),
            label: strings::text(Arg::ProfileRow { n, current: current == Some(n) }),
        })
        .collect()
}

/// How a target reads in a menu row and on the badge: `codex P2`, or
/// the bare name for gemini's default home.
pub(super) fn target_name(to: Agent, profile: u8) -> String {
    match (to, profile) {
        (Agent::Gemini | Agent::Kimi, 0) => to.key().to_string(),
        _ => format!("{} P{profile}", to.key()),
    }
}

/// The rows a pane running `from` offers: one per account of each other
/// agent.
pub fn menu_rows(from: Agent) -> Vec<marspot::shell_proto::PaneBadgeMenuItem> {
    let rows = |to: Agent| {
        signed_in(to).into_iter().map(move |(n, _)| marspot::shell_proto::PaneBadgeMenuItem {
            tag: handoff_tag(from, to, n),
            label: strings::text(Arg::HandOffTo(&target_name(to, n))),
        })
    };
    from.others().into_iter().flat_map(rows).collect()
}
