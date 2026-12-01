//! The badge's right-click menu: pick the account profile.
//!
//! The pane is the unit — one pane's choice must not move the global
//! config every other pane starts from.
//!
//! Profiles, not reasoning effort.  Effort is one `-c` override away
//! and codex has its own key for it; which ACCOUNT a pane is talking to
//! is the thing a terminal is in a position to know and the user has
//! no other one-click way to change.  Whatever profiles exist are
//! listed, and if that is one, it is one.

use marspot::shell_proto::PaneBadgeMenuItem;
use marspot::ui::strings::{self, Arg};

use super::{profile_dirs, CodexPlugin};
use crate::plugins::{handoff, LogLevel, PluginHost};

impl CodexPlugin {
    pub(super) fn menu_rows(&self, host: &dyn PluginHost, sid: u64) -> Vec<PaneBadgeMenuItem> {
        let Some(pane) = self.panes.get(&sid) else {
            // A badge with nothing behind it: say so rather than open
            // an empty menu, which is indistinguishable from a click
            // that missed.
            host.log(LogLevel::Warn, "badge_menu.no_codex", &format!("shelld_session={sid} has a badge but no codex"));
            return Vec::new();
        };
        let dirs = profile_dirs();
        if dirs.is_empty() {
            host.log(LogLevel::Warn, "badge_menu.no_profiles", "no ~/.codex-profile-N directories; nothing to switch between");
            return Vec::new();
        }
        let current = pane.profile;
        let mut rows: Vec<_> = dirs
            .iter()
            .map(|(n, _)| PaneBadgeMenuItem {
                // The tag carries the profile number, so a menu built
                // from one directory listing and acted on against
                // another (a profile created between the two) cannot
                // pick the wrong row by index.
                tag: handoff::profile_tag(handoff::Agent::Codex, *n),
                label: strings::text(Arg::ProfileRow { n: *n, current: current == Some(*n) }),
            })
            .collect();
        rows.extend(handoff::menu_rows(handoff::Agent::Codex));
        rows
    }
}
