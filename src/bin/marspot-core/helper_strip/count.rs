//! The `+N` after a pane's title: how many panes are under it, from
//! the core's record of parents, which the strip, the sidebar and the
//! helper panel list from too, less the rows the user cleared.  The
//! title draws it where the strip is not drawn (`publish_helpers`).
//!
//! A count is capped at as many rows as a strip has; one the cap cut
//! carries `COUNT_MORE` and is drawn `24+`, and the sidebar's sum of
//! them says `+` too when any of its terms does.

use super::*;
use marspot::ui::components::title_helpers::COUNT_MORE;
use std::hash::{Hash, Hasher};

/// The number a count says, without whether the cap cut it.
#[cfg(test)]
pub(super) fn number(count: u32) -> usize {
    (count & !COUNT_MORE) as usize
}

impl CoreApp {
    /// Whether the user cleared the row of pane `sid`, as it is now.
    pub(in super::super) fn row_dismissed(&self, sid: u64) -> bool {
        let fam = &self.pane_control.shadows.family;
        fam.dismissed.holds(sid, self.pane_control.strips.run_of(sid))
    }

    /// How many panes the title of pane `sid` counts: every pane under
    /// it but those whose rows the user cleared, at most as many as a
    /// strip lists, with `COUNT_MORE` when that cut it.
    pub(in super::super) fn shadows_counted(&self, sid: u64) -> u32 {
        let fam = &self.pane_control.shadows.family;
        let n = fam.count_where(sid, |c| !self.row_dismissed(c));
        let cap = HELPER_STRIP_ROWS as u32;
        if n > cap { cap | COUNT_MORE } else { n }
    }

    /// How many panes the sidebar says there are under top panes: the
    /// sum of what their titles count, with `COUNT_MORE` when the cap
    /// cut any.  Nothing is allocated.
    pub(in super::super) fn helpers_counted(&self) -> u32 {
        let fam = &self.pane_control.shadows.family;
        // each top pane once: at the child with the lowest session id
        let first = |c: u64, root: u64| !fam.parents.keys().any(|o| *o < c && *o != root && fam.root(*o) == root);
        fam.parents
            .keys()
            .map(|c| (*c, fam.root(*c)))
            .filter(|&(c, root)| root != c && first(c, root))
            .map(|(_, root)| self.shadows_counted(root))
            .fold(0, |sum, n| ((sum & !COUNT_MORE) + (n & !COUNT_MORE)) | ((sum | n) & COUNT_MORE))
    }

    /// Once a loop turn, before anything returns early: when what the
    /// counts are made of changed, a frame for each window whose `+N`s
    /// or sidebar total changed.  The strip's own redraw does not cover
    /// these: the `+N` is drawn exactly where no strip is.
    pub(super) fn counts_follow(&mut self) {
        let made_of = self.strips_made_of();
        if self.strips.counted_from == made_of {
            return;
        }
        self.strips.counted_from = made_of;
        let total = self.helpers_counted();
        for wi in 0..self.windows.len() {
            let mut h = std::collections::hash_map::DefaultHasher::new();
            total.hash(&mut h);
            for sid in self.windows[wi].panes.iter().filter_map(Pane::shelld_session_id) {
                let n = if self.strips.drawn(sid) { 0 } else { self.shadows_counted(sid) };
                n.hash(&mut h);
            }
            let (id, fp) = (self.windows[wi].window_id, h.finish());
            let shown = &mut self.strips.counts_shown;
            match shown.iter_mut().find(|s| s.0 == id) {
                Some(s) if s.1 == fp => continue,
                Some(s) => s.1 = fp,
                None => shown.push((id, fp)),
            }
            self.windows[wi].needs_render = true;
        }
        let windows = &self.windows;
        self.strips.counts_shown.retain(|s| windows.iter().any(|w| w.window_id == s.0));
    }

    /// Take what the shell said of a pane's helpers: it describes the
    /// rows, and decides neither the count nor which panes are listed.
    pub(in super::super) fn take_helper_strip(&mut self, m: marspot::shell_proto::HelperStrip) {
        self.pane_control.strips.take(m);
    }

    /// Clear the row of pane `sid` from the strips, for the run the
    /// shell describes it in now.
    pub(in super::super) fn dismiss_row(&mut self, sid: u64) {
        let run = self.pane_control.strips.run_of(sid);
        lx_event!("HELPER_STRIP_DISMISSED", "the user cleared a row of a strip", session = sid, run = run);
        self.pane_control.shadows.family.dismiss(sid, run);
        // the sidebar's total is drawn in every window
        for w in &mut self.windows {
            w.needs_render = true;
        }
    }
}

/// The title's count of `root` is the number of panes its strip lists,
/// every pane under it is one of them, and no row cleared is.
#[cfg(test)]
pub(super) fn assert_counted_as_reached(app: &CoreApp, root: u64) {
    let fam = &app.pane_control.shadows.family;
    let host = app.strips.hosts.get(&root);
    let kids: Vec<u64> = fam.children(root).into_iter().filter(|k| !app.row_dismissed(*k)).collect();
    let listed: Vec<u64> = host.map_or(Vec::new(), |h| (0..h.listed()).filter_map(|i| h.sid_at(i)).collect());
    if app.strips.on && !kids.is_empty() {
        let fits = kids.len() <= HELPER_STRIP_ROWS;
        assert!(!fits || kids.iter().all(|k| listed.contains(k)), "every pane under {root} is listed: {kids:?} in {listed:?}");
        let panes = host.map_or(0, host::Host::panes);
        assert_eq!(panes, number(app.shadows_counted(root)), "the title's count and the strip's panes of {root}");
    }
    assert!(listed.iter().all(|s| !app.row_dismissed(*s)), "no cleared row of {root} is listed: {listed:?}");
    let counted = app.shadows_counted(root);
    assert_eq!(number(counted), kids.len().min(HELPER_STRIP_ROWS), "the count is of the panes under {root}");
    assert_eq!(counted & COUNT_MORE != 0, kids.len() > HELPER_STRIP_ROWS, "the count says when the cap cut it");
}

#[cfg(test)]
#[path = "plain_tests.rs"]
mod plain_tests;

#[cfg(test)]
#[path = "mark_tests.rs"]
mod mark_tests;

#[cfg(test)]
#[path = "cap_tests.rs"]
mod cap_tests;
