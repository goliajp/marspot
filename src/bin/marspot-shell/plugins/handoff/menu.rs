//! The accounts of each agent, and the menu rows that offer them.

use std::path::PathBuf;

use super::tags::{handoff_tag, profile_tag};
use super::transcript::Agent;
use crate::plugins::{claudecode, codex, gemini, kimi};
use marspot::ui::strings::{self, Arg};

/// An agent's account profiles: number and directory.  gemini or kimi
/// with no numbered profile has its default home, as number 0.
pub fn profiles(a: Agent) -> Vec<(u8, PathBuf)> {
    match a {
        Agent::Claude => {
            let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return Vec::new() };
            claudecode::discover_profiles()
                .into_iter()
                .map(|n| (n, home.join(format!(".claude-profile-{n}"))))
                .collect()
        }
        Agent::Codex => codex::profile_dirs(),
        Agent::Gemini => gemini::handoff_homes(),
        Agent::Kimi => kimi::handoff_homes(),
    }
}

/// The profiles of `a` someone is logged in to.  Whatever offers or
/// picks an account takes it from here: an agent started on any other
/// stops at its login screen.  Read again at every call, so a profile
/// counts from the moment its login is written.
pub fn signed_in(a: Agent) -> Vec<(u8, PathBuf)> {
    let who = crate::plugins::usage::login_read::signed_in::who;
    profiles(a).into_iter().filter(|(_, home)| who(a, home).is_some()).collect()
}

/// The numbered profiles of `a` a pane on `current` offers to switch
/// among, its own with them, marked as the one it is on.
pub fn own_rows(a: Agent, current: Option<u8>) -> Vec<marspot::shell_proto::PaneBadgeMenuItem> {
    let in_use = |n: u8, home: &std::path::Path| current == Some(n) || crate::plugins::usage::login_read::signed_in::who(a, home).is_some();
    profiles(a)
        .into_iter()
        .filter(|(n, home)| *n != 0 && in_use(*n, home))
        .map(|(n, _)| marspot::shell_proto::PaneBadgeMenuItem {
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
