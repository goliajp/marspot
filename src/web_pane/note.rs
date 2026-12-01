//! What a web pane says in place of its page, in its small grid.

use super::{Note, Unspoken, WebPane};
use crate::grid::Grid;
use crate::ui::strings::{self, Arg};

impl std::fmt::Display for Note {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl WebPane {
    pub(super) fn paint(&mut self) {
        self.rev += 1;
        let (cols, rows) = (self.grid.cols(), self.grid.rows());
        self.grid = Grid::new(cols, rows);
        let text = match &self.note {
            // the page covers the pane; text under it would show through
            Note::Shown => return,
            Note::Opening => strings::text(Arg::WebOpening(&self.url)),
            Note::Unspoken(side, ours, u) => {
                let theirs = match u {
                    Unspoken::TooOld(Some(r)) | Unspoken::TooNew(r) => Some((r.min, r.cur)),
                    Unspoken::TooOld(None) | Unspoken::Bad(_) => None,
                };
                strings::text(Arg::WebVersion { side, theirs, ours: (ours.min, ours.cur) })
            }
            Note::Failed(why) => strings::text(Arg::WebFailed(why)),
            // drawn over the last picture of the page, which stays
            Note::Lost(why) => strings::text(Arg::WebLost(why)),
        };
        let row = 1u16.min(rows.saturating_sub(1));
        crate::pane_message::put(&mut self.grid, 2, row, &text);
    }
}
