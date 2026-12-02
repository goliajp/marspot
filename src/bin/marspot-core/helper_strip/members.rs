//! Which panes each strip lists, and the rule that ties the strip, the
//! title's `+N`, the sidebar and the helper panel together.
//!
//! The rule: the panes under a top pane are those the core's record of
//! parents puts there, wherever each is shown and whoever made it a
//! child.  The strip lists every one of them but those whose rows the
//! user cleared (and the rows of helpers gone: the shell says so, or the
//! pane ended here).  The sidebar's tree and the helper panel list every
//! child, cleared or not.  The title's `+N` and the sidebar's helper
//! total count the rows not cleared: the `+N` of a top pane is how many
//! its strip lists, at most `HELPER_STRIP_ROWS` (24), and the total is
//! the sum of the `+N`s.  Where that cap cuts a count it is shown `24+`
//! (and the total with a `+`), so the number shown is never less than
//! the state without saying so.  A cleared row is the
//! pane's state, kept across a restart, until the shell describes the
//! pane in another run.  The title draws the `+N` exactly when the
//! strip is not drawn; a press on it opens the panel, which lists them
//! all.
//! Whether the strip is drawn is decided by its rows and the pane's
//! cell alone: it is wanted whenever a pane is listed and the pane is
//! in a cell tall enough, and only the moment its rows are taken waits
//! (the user typing, the agent's own list settling, the pane held).

use marspot_term::id_hash::IdMap;
use super::host::Sources;
use super::*;
use marspot::shell_proto::{StripAgent, StripRow, StripState};

impl CoreApp {
    /// What the strips are made of, folded: they are worked out again
    /// when it changes.
    pub(super) fn strips_made_of(&self) -> (u64, u64) {
        (self.pane_control.strips.changes(), self.pane_control.shadows.family.changes())
    }

    /// Work the rows out again if what they are made of changed since:
    /// a frame never draws rows the panes' state no longer says, however
    /// the loop's turn was ordered.  Whether any changed.
    pub(super) fn strips_fresh(&mut self) -> bool {
        self.strips.on && self.strips.heard != self.strips_made_of() && self.relist_strips()
    }

    /// Work out every strip's rows again: one for each top pane with
    /// panes under it or rows of the shell's, none for any other.
    /// Whether any changed.
    pub(super) fn relist_strips(&mut self) -> bool {
        let mut changed = false;
        let fam = &self.pane_control.shadows.family;
        let records = &self.pane_control.strips;
        let mut roots: Vec<u64> = fam.parents.keys().map(|s| fam.root(*s)).collect();
        roots.extend(records.all().filter(|r| !r.is_empty()).map(|r| r.root_sid));
        roots.sort_unstable();
        roots.dedup();
        let others = |sid: u64| records.all().flat_map(|r| r.rows.iter()).find(|r| r.sid == sid && !r.gone);
        let (titles, cwds) = (&self.pane_titles, &self.pane_cwds);
        let bare = |sid: u64| bare_row(sid, titles, cwds, &fam.names);
        let dismissed = |sid: u64| fam.dismissed.holds(sid, records.run_of(sid));
        let ended = |sid: u64| fam.ended(sid);
        for (root, host) in self.strips.hosts.iter_mut().filter(|(r, _)| roots.binary_search(r).is_err()) {
            let record = records.of(*root);
            changed |= host.relist(&Sources { panes: &[], record, others: &others, bare: &bare, dismissed: &dismissed, ended: &ended });
        }
        let windows = &self.windows;
        let met = &self.strips.met;
        // a pane in a window is met first, to learn whether an earlier
        // core left it a strip
        roots.retain(|r| self.strips.hosts.contains_key(r) || met.contains(r) || !windows.iter().any(|w| w.panes.iter().any(|p| p.shelld_session_id() == Some(*r))));
        for root in roots {
            let panes = fam.children(root);
            let src = Sources { panes: &panes, record: records.of(root), others: &others, bare: &bare, dismissed: &dismissed, ended: &ended };
            changed |= self.strips.hosts.entry(root).or_default().relist(&src);
        }
        self.strips.heard = self.strips_made_of();
        changed
    }
}

type Names = IdMap<u64, String>;

/// The row of a pane the shell has said nothing of yet: what the
/// sidebar calls it, else its directory (as it was when the pane was
/// counted: nothing is read here), else its code, and no figures.
fn bare_row(sid: u64, titles: &Names, cwds: &Names, registered: &Names) -> StripRow {
    let base = |p: &str| std::path::Path::new(p).file_name()?.to_str().map(str::to_string);
    let number = marspot_term::pane_code::known(sid);
    let name = [titles.get(&sid).cloned(), cwds.get(&sid).and_then(|p| base(p)), registered.get(&sid).cloned()]
        .into_iter()
        .flatten()
        .find(|n| !n.is_empty())
        .unwrap_or_else(|| number.map_or_else(|| sid.to_string(), |n| format!("{n:04}")));
    StripRow {
        sid,
        number,
        state: StripState::Idle,
        agent: StripAgent::Other,
        gone: false,
        had_tool: true,
        plain: true,
        started_ms: 0,
        worked_ms: 0,
        running_since_ms: None,
        ended_ms: None,
        tokens: None,
        name,
        model: String::new(),
        task: String::new(),
    }
}

#[cfg(test)]
#[path = "family_tests.rs"]
mod family_tests;

#[cfg(test)]
#[path = "family_case_tests.rs"]
mod family_case_tests;

#[cfg(test)]
#[path = "family_world.rs"]
mod family_world;

#[cfg(test)]
#[path = "family_check.rs"]
mod family_check;
