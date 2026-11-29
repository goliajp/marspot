//! The sidebar's mark on a kept pane whose agent does not run: the shell
//! decides it (the keeper left the pane to its person) and says so with
//! `PaneKept`; the core only draws it.

use super::sidebar_tree::{Row, RowPane};
use super::*;
use crate::pane_control::Route;

impl CoreApp {
    /// A `PaneKept` from L1: pane `sid` marked, or no longer.
    pub(crate) fn kept_marked(&mut self, payload: &[u8]) -> Route {
        let Ok((sid, marked)) = marspot::shell_proto::decode_pane_kept(payload) else {
            lx_warn!("core.pane_kept.malformed", "a PaneKept frame that does not read", len = payload.len());
            return Route::Unanswerable;
        };
        let changed = if marked { self.pane_control.kept_marks.insert(sid) } else { self.pane_control.kept_marks.remove(&sid) };
        if changed {
            lx_event!("PANE_KEPT_MARK", "a kept pane's mark changed", session = sid, marked = marked as u32);
            // any window's sidebar may list it
            self.windows.iter_mut().for_each(|w| w.needs_render = true);
        }
        Route::Unanswerable
    }

    /// Whether row `row` of window `wi` is a marked kept pane.
    pub(crate) fn row_kept_marked(&self, wi: usize, row: &Row) -> bool {
        if self.pane_control.kept_marks.is_empty() {
            return false;
        }
        let sid = match row.pane {
            RowPane::Slot(i) => win!(self, wi).panes.get(i).and_then(Pane::shelld_session_id),
            RowPane::Other(s) => Some(s),
        };
        sid.is_some_and(|s| self.pane_control.kept_marks.contains(&s))
    }
}
