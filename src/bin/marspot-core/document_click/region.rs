use marspot_term::grid::{Cell, Grid};
use std::ops::Range;

const MAX_BYTES: usize = 2048;
const CODEX_INDENT: u16 = 2;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct DocumentRegion {
    pub(super) label: String,
    pub(super) wrapped: Vec<String>,
    pub(super) row_prefix: String,
    pub(super) row_suffix: String,
}

struct View<'a> {
    grid: &'a Grid,
    offset: u16,
}

impl View<'_> {
    fn cell(&self, col: u16, row: u16) -> Cell {
        self.grid.cell_at_view(self.offset, col, row)
    }

    fn text(&self, row: u16, cols: Range<u16>) -> String {
        let mut text = String::new();
        for col in cols {
            let cell = self.cell(col, row);
            if cell.attrs.invisible() {
                text.push(' ');
            } else if let Some(cluster) = self.grid.cluster_text(&cell) {
                text.push_str(cluster);
            } else if cell.ch != '\0' {
                text.push(cell.ch);
            }
        }
        text
    }

    fn joins(&self, row: u16, end: u16) -> bool {
        if self.grid.wrapped_at_view(self.offset, row + 1) {
            return end == self.grid.cols();
        }
        // Codex positions continuations itself, including on a wide glyph
        // that cannot fit in the last cell of its text area.
        self.grid.cols() - end <= 2
            && (end..self.grid.cols()).all(|col| self.cell(col, row).ch == ' ')
            && (0..CODEX_INDENT).all(|col| self.cell(col, row + 1).ch == ' ')
    }
}

fn styled(cell: Cell, anchor: Cell) -> bool {
    cell.attrs.underline
        && !cell.attrs.invisible()
        && cell.attrs.fg == anchor.attrs.fg
        && cell.attrs.link_id() == 0
}

fn span(view: &View<'_>, row: u16, col: u16, anchor: Cell) -> Range<u16> {
    let cell = |c| view.cell(c, row);
    let mut start = col;
    while start > 0 {
        let previous = start - 1 - u16::from(start > 1 && cell(start - 1).ch == '\0');
        if !styled(cell(previous), anchor) {
            break;
        }
        start = previous;
    }
    let mut end = col + 1;
    while end < view.grid.cols() && (cell(end).ch == '\0' || styled(cell(end), anchor)) {
        end += 1;
    }
    start..end
}

pub(super) fn at(grid: &Grid, offset: u16, col: u16, row: u16) -> Option<DocumentRegion> {
    if col >= grid.cols() || row >= grid.rows() {
        return None;
    }
    let view = View { grid, offset };
    let col = col.checked_sub(u16::from(view.cell(col, row).ch == '\0'))?;
    let anchor = view.cell(col, row);
    if !styled(anchor, anchor) {
        return None;
    }
    let clicked = span(&view, row, col, anchor);
    if anchor.ch.is_whitespace()
        && (view.text(row, clicked.start..col).trim().is_empty()
            || view.text(row, col + 1..clicked.end).trim().is_empty())
    {
        return None;
    }
    let label = view.text(row, clicked.clone()).trim().to_owned();
    let row_prefix = view.text(row, 0..clicked.start);
    let row_suffix = view.text(row, clicked.end..grid.cols());
    let wrapped = wrapped_parts(&view, row, clicked, anchor);
    (!label.is_empty()
        && [&label, &row_prefix, &row_suffix]
            .iter()
            .all(|s| s.len() <= MAX_BYTES))
    .then_some(DocumentRegion {
        label,
        wrapped,
        row_prefix,
        row_suffix,
    })
}

fn wrapped_parts(view: &View<'_>, row: u16, clicked: Range<u16>, anchor: Cell) -> Vec<String> {
    let (mut row, mut part) = start(view, row, clicked, anchor);
    let mut parts = Vec::new();
    let mut bytes = 0;
    loop {
        let text = view.text(row, part.clone());
        let text = text.trim();
        bytes += text.len();
        if text.is_empty() || bytes > MAX_BYTES {
            return Vec::new();
        }
        parts.push(text.to_owned());
        if row + 1 == view.grid.rows() || !view.joins(row, part.end) {
            break;
        }
        let col = continuation(view, row + 1);
        if col >= view.grid.cols() || !styled(view.cell(col, row + 1), anchor) {
            break;
        }
        row += 1;
        part = span(view, row, col, anchor);
    }
    if parts.len() == 1 {
        parts.clear();
    }
    parts
}

fn continuation(view: &View<'_>, row: u16) -> u16 {
    if view.grid.wrapped_at_view(view.offset, row) {
        0
    } else {
        CODEX_INDENT
    }
}

fn start(
    view: &View<'_>,
    mut row: u16,
    mut current: Range<u16>,
    anchor: Cell,
) -> (u16, Range<u16>) {
    let mut bytes = 0;
    while row > 0 && current.start == continuation(view, row) {
        let col = (0..view.grid.cols())
            .rev()
            .find(|&col| view.cell(col, row - 1).ch != ' ');
        let Some(mut col) = col else { break };
        col -= u16::from(col > 0 && view.cell(col, row - 1).ch == '\0');
        if !styled(view.cell(col, row - 1), anchor) {
            break;
        }
        let prev = span(view, row - 1, col, anchor);
        if !view.joins(row - 1, prev.end) {
            break;
        }
        bytes += usize::from(prev.end - prev.start);
        if bytes > MAX_BYTES {
            break;
        }
        current = prev;
        row -= 1;
    }
    (row, current)
}

#[cfg(test)]
mod tests {
    use super::*;
    use marspot_term::terminal::Terminal;

    const LINK: &str = "\x1b[4m\x1b[38;2;137;180;250;49m";
    const RESET: &str = "\x1b[24m\x1b[39;49m";

    #[test]
    fn every_cell_of_adjacent_cjk_links_including_positioned_wrap_is_hit() {
        let mut terminal = Terminal::new(72, 5);
        terminal.feed(format!(
            "\x1b[2;53H{LINK}查\x1b[2;55H看\x1b[2;57H存\x1b[2;59H储\x1b[2;61H报\x1b[2;63H告\x1b[2;65H{RESET} · {LINK}查\x1b[2;70H看\x1b[3;3H逐\x1b[3;5H版\x1b[3;7H公\x1b[3;9H式\x1b[3;11H审\x1b[3;13H阅{RESET}"
        ).as_bytes());
        let grid = terminal.grid();
        assert!(!grid.wrapped_at_view(0, 2));
        for col in 52..64 {
            assert_eq!(
                at(grid, 0, col, 1).unwrap().label,
                "查看存储报告",
                "col {col}"
            );
        }
        for (row, cols) in [(1, 67..71), (2, 2..14)] {
            for col in cols {
                assert_eq!(
                    at(grid, 0, col, row).unwrap().wrapped,
                    ["查看", "逐版公式审阅"],
                    "{row}:{col}"
                );
            }
        }
        for (row, col) in [(1, 65), (1, 71), (2, 1), (2, 14)] {
            assert!(at(grid, 0, col, row).is_none(), "{row}:{col}");
        }
    }

    #[test]
    fn duplicated_table_labels_keep_their_own_context() {
        let mut terminal = Terminal::new(72, 3);
        terminal.feed(
            format!(
                "\x1b[1;4H登录页\x1b[1;16H{LINK}查看截图{RESET}\x1b[1;28H{LINK}查看截图{RESET}"
            )
            .as_bytes(),
        );
        let grid = terminal.grid();
        let left = at(grid, 0, 15, 0).unwrap();
        let right = at(grid, 0, 34, 0).unwrap();
        assert_eq!(left.label, right.label);
        assert_eq!(left.row_prefix.trim(), "登录页");
        assert_eq!(left.row_suffix.trim(), "查看截图");
        assert_eq!(
            right.row_prefix.split_whitespace().collect::<Vec<_>>(),
            ["登录页", "查看截图"]
        );
        assert!(right.row_suffix.trim().is_empty());
    }

    #[test]
    fn terminal_wrap_and_scrolled_view_use_the_grid_rows() {
        let mut terminal = Terminal::new(8, 3);
        terminal.feed(format!("123456{LINK}查看报告{RESET}\r\n\r\n").as_bytes());
        let grid = terminal.grid();
        assert!(grid.wrapped_at_view(1, 1));
        assert_eq!(at(grid, 1, 7, 0).unwrap().wrapped, ["查", "看报告"]);
        assert_eq!(at(grid, 1, 3, 1).unwrap().wrapped, ["查", "看报告"]);
    }
}
