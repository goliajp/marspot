//! Writing cells, and what the grid keeps knowing about each row
//! while it is written.
//!
//! A row that scrolls off is filed without its blank tail, as runs of
//! cells that share their attributes.  Finding the tail by comparing
//! cells from the right edge inwards, and the runs by comparing every
//! cell's attributes with its neighbour's, cost two looks at every
//! cell of every line.  The marks hand over what the writes already
//! knew.  Every write raises them, a row filled with default cells
//! resets them, and anything that moves rows about either carries
//! them along or gives them up for the full width.

use super::row_styles::RowStyles;
use super::{Cell, CellAttrs, Grid, StoredCell};

/// Upper bounds on where a row stops being interesting; never exact.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RowMark {
    /// Every cell at or past this column is `Cell::default()`.
    pub end: u16,
    /// Every cell at or past this column carries the default attributes.
    pub plain_from: u16,
    /// A character past 0x7F may be in the row.  A guess for whoever
    /// encodes the row, which is right either way.
    pub wide: bool,
    /// A cell of the row may carry an OSC 8 link id.  Kept only by the
    /// writes that put one there, cleared by `Grid::settle_links`.
    pub links: bool,
    /// The attribute numbers in the row, kept only by a grid whose
    /// history is in RAM (see `row_styles`).
    pub styles: RowStyles,
}

impl RowMark {
    /// A row about which nothing is known.
    pub(super) fn unknown(cols: u16) -> Self {
        RowMark { end: cols, plain_from: cols, wide: false, links: true, styles: RowStyles::UNKNOWN }
    }

    /// A row every cell of which is `fill`.
    pub(super) fn filled(fill: Cell, cols: u16) -> Self {
        if fill.is_default() { RowMark::default() } else { RowMark::unknown(cols) }
    }
}

impl CellAttrs {
    /// Whether these are the default attributes: one compare of the
    /// sixteen bytes, where `==` goes a field at a time.
    #[inline(always)]
    pub fn is_default(&self) -> bool {
        let words = self as *const CellAttrs as *const u64;
        // SAFETY: `CellAttrs` is `repr(C)`, sixteen bytes, with its
        // padding spelt out as a field and every byte initialised
        // (asserted beside `Cell`); the two reads cover exactly those
        // bytes and make no claim about alignment.
        unsafe { words.read_unaligned() | words.add(1).read_unaligned() == 0 }
    }
}

impl CellAttrs {
    /// Whether these are the default attributes, whatever the cluster
    /// flag and the link id say: the colours, the five switches and
    /// SGR 8 and 5.
    #[inline(always)]
    pub fn is_plain(&self) -> bool {
        let words = self as *const CellAttrs as *const u64;
        // SAFETY: as in `is_default`
        unsafe { words.read_unaligned() | (words.add(1).read_unaligned() & 0x06FF_FFFF_FFFF) == 0 }
    }
}

impl Cell {
    /// Whether this is `Cell::default()`.
    #[inline(always)]
    pub fn is_default(&self) -> bool {
        self.ch == ' ' && self.attrs.is_default()
    }
}

impl Grid {
    /// Overwrite a single cell.  Caller is responsible for valid coords.
    pub fn set_cell(&mut self, col: u16, row: u16, cell: Cell) {
        debug_assert!(col < self.cols && row < self.rows);
        let pr = self.phys_row(row);
        let idx = pr * self.cols as usize + col as usize;
        // the default attributes are number 0 in either numbering, and
        // need no note
        if cell.attrs.is_plain() {
            self.cells[idx] = StoredCell::from_cell(&cell, 0);
        } else {
            self.put(idx, cell);
            let id = self.cells[idx].style_id();
            if self.notes_styles() {
                self.marks[pr].styles.note(id);
            }
        }
        let mark = &mut self.marks[pr];
        if col >= mark.end {
            mark.end = col + 1;
        }
        if col >= mark.plain_from && !cell.attrs.is_default() {
            mark.plain_from = col + 1;
        }
        mark.wide |= cell.ch as u32 >= 0x80;
        mark.links |= cell.attrs.link_id() != 0;
    }

    /// [`Self::set_cell`] for a character in the pen `attrs`, as the
    /// per-character print path writes one: in the default attributes
    /// it is stored as it is, with nothing to look up, check or note.
    #[inline]
    pub fn set_char(&mut self, col: u16, row: u16, ch: char, attrs: &CellAttrs) {
        if !attrs.is_default() {
            self.set_cell(col, row, Cell { ch, attrs: *attrs });
            return;
        }
        debug_assert!(col < self.cols && row < self.rows);
        let pr = self.phys_row(row);
        self.cells[pr * self.cols as usize + col as usize] = StoredCell::new(ch, 0);
        let mark = &mut self.marks[pr];
        if col >= mark.end {
            mark.end = col + 1;
        }
        mark.wide |= ch as u32 >= 0x80;
    }

    /// [`Self::set_cell`] for a cell the pool made for a cluster, in the
    /// default pen: only the cluster flag sets it apart from the default.
    #[inline]
    pub fn set_plain_cluster(&mut self, col: u16, row: u16, cell: Cell) {
        debug_assert!(col < self.cols && row < self.rows && cell.attrs.is_plain());
        let pr = self.phys_row(row);
        let stored = StoredCell::from_cell(&cell, 0);
        self.cells[pr * self.cols as usize + col as usize] = stored;
        let mark = &mut self.marks[pr];
        if col >= mark.end {
            mark.end = col + 1;
        }
        if col >= mark.plain_from && stored.run_key() != 0 {
            mark.plain_from = col + 1;
        }
        mark.wide |= cell.ch as u32 >= 0x80;
    }

    /// The whole of `row`, and its marks for the caller to keep: after
    /// writing cells it must leave each bound at least where it wrote,
    /// and, when [`Self::notes_styles`], note each attribute number it
    /// wrote.
    /// One ring-index resolve for a run of any length.
    // as a call it cost seventeen instructions a run of text
    #[inline(always)]
    pub fn row_and_mark_mut(&mut self, row: u16) -> (&mut [StoredCell], &mut RowMark) {
        debug_assert!(row < self.rows);
        let pr = self.phys_row(row);
        let cols = self.cols as usize;
        (&mut self.cells[pr * cols..(pr + 1) * cols], &mut self.marks[pr])
    }

    /// Whether writes note the numbers each row holds; see
    /// `row_styles`.  Not while numbering by position: a row moved to
    /// another place takes that place's numbers.
    #[inline(always)]
    pub fn notes_styles(&self) -> bool {
        self.notes_styles && !self.styles.is_positional()
    }

    /// The cells were renumbered: what the rows' marks say about their
    /// numbers is not true any more.
    pub(super) fn forget_row_styles(&mut self) {
        self.marks.iter_mut().for_each(|m| m.styles = RowStyles::UNKNOWN);
    }

    /// Every row was filled with `fill`.
    pub(super) fn reset_row_marks_for_fill(&mut self, fill: Cell) {
        let mark = RowMark::filled(fill, self.cols);
        self.marks.iter_mut().for_each(|m| *m = mark);
    }

    /// Rows were rebuilt wholesale: nothing is known about them.
    pub(super) fn forget_row_marks(&mut self) {
        self.marks.clear();
        self.marks.resize(self.rows as usize, RowMark::unknown(self.cols));
    }

    /// Whether every row is what its marks promise: default cells from
    /// `end` on, default attributes from `plain_from` on.  For tests
    /// and debug builds.
    pub fn row_marks_hold(&self) -> bool {
        let cols = self.cols as usize;
        self.marks.len() == self.rows as usize
            && self.marks.iter().enumerate().all(|(pr, mark)| {
                let row = &self.cells[pr * cols..(pr + 1) * cols];
                let (end, plain) = (mark.end as usize, mark.plain_from as usize);
                end <= cols
                    && plain <= cols
                    && row[end..].iter().all(|c| *c == StoredCell::BLANK)
                    && row[plain..].iter().all(|c| c.run_key() == 0)
                    && (mark.wide || row.iter().all(|c| c.ch_bits() < 0x80))
                    && (mark.links || row.iter().all(|c| c.link_id() == 0))
                    && (!self.notes_styles()
                        || mark.styles.known().is_none_or(|ids| {
                            row.iter().all(|c| c.style_id() == 0 || ids[c.style_id() as usize % ids.len()] == c.style_id())
                        }))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Cell, CellAttrs, Color, Grid};

    /// xorshift: the test needs a spread of operations, not randomness
    fn next(s: &mut u64) -> u64 {
        *s ^= *s << 13;
        *s ^= *s >> 7;
        *s ^= *s << 17;
        *s
    }

    /// The byte compare answers what `==` answers.
    #[test]
    fn the_default_attributes_are_told_from_any_others() {
        let plain = CellAttrs::default();
        assert!(plain.is_default() && Cell::default().is_default());
        let others = [
            CellAttrs { fg: Color::indexed(0), ..plain },
            CellAttrs { bg: Color::rgb(0, 0, 0), ..plain },
            CellAttrs { bold: true, ..plain },
            CellAttrs { italic: true, ..plain },
            CellAttrs { underline: true, ..plain },
            CellAttrs { reverse: true, ..plain },
            CellAttrs { dim: true, ..plain },
            CellAttrs { _pad: [super::super::FLAG_CLUSTER, 0, 0], ..plain },
        ];
        for attrs in others {
            assert_ne!(attrs, plain);
            assert!(!attrs.is_default(), "{attrs:?}");
            assert!(!Cell { ch: ' ', attrs }.is_default());
        }
        assert!(!Cell::from('x').is_default());
    }

    /// A snapshot carries cells, not marks: the image that applies it
    /// has to know its rows as well as the one that wrote it, or the
    /// rows on screen at an update would be filed without their tails.
    #[test]
    fn rows_restored_from_a_snapshot_are_filed_whole() {
        use crate::terminal::Terminal;
        let mut old = Terminal::new(12, 3);
        old.feed(b"one\r\n\x1b[31mtwo words\x1b[0m\r\nthree");
        let mut new = Terminal::new(12, 3);
        new.apply_snapshot(&old.serialize_snapshot_live()).expect("the snapshot applies");
        assert!(new.grid().row_marks_hold());
        new.feed(b"\r\nfour\r\nfive\r\nsix");
        assert!(new.grid().row_marks_hold());
        let filed: Vec<String> = (0..new.grid().scrollback_len())
            .map(|at| new.grid().scrollback_line(at).expect("a filed line").iter().map(|c| c.ch).collect())
            .map(|line: String| line.trim_end().to_string())
            .collect();
        assert_eq!(filed, ["one", "two words", "three"]);
        let red = new.grid().scrollback_line(1).expect("the second line")[8].attrs;
        assert!(!red.is_default(), "the colour of a restored row is filed with it");
    }

    #[test]
    fn the_marks_hold_through_writes_scrolls_and_resizes() {
        let mut s = 0x9E37_79B9_7F4A_7C15u64;
        let red = Cell {
            ch: ' ',
            attrs: CellAttrs { bg: Color::indexed(1), ..CellAttrs::default() },
        };
        for (cols, rows) in [(7u16, 3u16), (40, 6), (2, 2)] {
            // a width change reflows the whole history: at the default
            // 10 000 lines the resizes were all of the test's time, while
            // the marks live on the screen; 200 lines still give a reflow
            // rows to pull back and push out
            let mut g = Grid::with_scrollback(cols, rows, 200);
            // an interpreter runs this a thousand times slower
            let steps = if cfg!(miri) { 400 } else { 20_000 };
            for step in 0..steps {
                let (cols, rows) = (g.cols(), g.rows());
                let col = (next(&mut s) % cols as u64) as u16;
                let row = (next(&mut s) % rows as u64) as u16;
                let fill = if next(&mut s).is_multiple_of(3) { red } else { Cell::default() };
                match next(&mut s) % 16 {
                    0..=6 => g.set_cell(col, row, Cell::from('x')),
                    7 => g.set_cell(col, row, red),
                    8 => g.set_cell(col, row, Cell::default()),
                    9 => {
                        let id = g.pen_id(&red.attrs).expect("shared numbering");
                        let (cells, mark) = g.row_and_mark_mut(row);
                        for c in &mut cells[..=col as usize] {
                            *c = crate::grid::PackedCell::new(' ', id);
                        }
                        mark.end = mark.end.max(col + 1);
                        mark.plain_from = mark.plain_from.max(col + 1);
                        mark.styles.note(id);
                    }
                    10 | 11 => g.scroll_up(1, fill),
                    12 => g.scroll_up_region(row.min(1), rows - 1, 1, fill),
                    13 => g.scroll_down_region(row, rows - 1, 1, fill),
                    14 => g.resize(cols, 2 + (next(&mut s) % 6) as u16),
                    _ => g.resize(2 + (next(&mut s) % 40) as u16, rows),
                }
                assert!(g.row_marks_hold(), "after step {step} at {cols}x{rows}");
                g.check_styles().unwrap_or_else(|e| panic!("after step {step}: {e}"));
            }
        }
    }
}
