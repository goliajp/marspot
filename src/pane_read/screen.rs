//! A pane's screen as text, with the size and cursor of the same frame.

use marspot_term::terminal::Terminal;

use super::{grid_of, live_frame, replayed, row_text_of, screen_text, scrollback_line, session_dir_of};

/// What [`screen_shaped`] read: the text, and the size and cursor of
/// the frame it came from.
pub struct Screen {
    pub text: String,
    pub cols: u16,
    pub rows: u16,
    /// None when no live frame was read (the screen came from the record)
    pub cursor: Option<(u16, u16)>,
}

/// What pane `sid` shows: `extra_lines` lines of history, then the
/// screen, trailing blank lines dropped.
pub fn screen(sid: u64, extra_lines: u16) -> std::io::Result<String> {
    screen_with(sid, extra_lines, None)
}

/// [`screen`], taking the history from `replay` (the tail of the
/// pane's record replayed, as [`replayed`] gives it) when the caller
/// has one already, so the record is not replayed a second time.
pub fn screen_with(sid: u64, extra_lines: u16, replay: Option<&Terminal>) -> std::io::Result<String> {
    screen_shaped(sid, extra_lines, replay).map(|s| s.text)
}

/// [`screen_with`], with the size and cursor of the frame the text was
/// read from: one mapping of the region, and no second frame that may
/// already differ from the first.
pub fn screen_shaped(sid: u64, extra_lines: u16, replay: Option<&Terminal>) -> std::io::Result<Screen> {
    let entry = marspot_term::session_registry::read_session_entry(sid)?;
    let Some(frame) = live_frame(&entry, true)? else {
        let text = screen_text(&session_dir_of(sid), entry.cols, entry.rows, extra_lines)?;
        return Ok(Screen { text, cols: entry.cols, rows: entry.rows, cursor: None });
    };
    let mut out: Vec<String> = Vec::new();
    if extra_lines > 0 {
        // history is only in the record
        let owned;
        let term = match replay {
            Some(t) => t,
            None => {
                owned = replayed(sid, entry.cols, entry.rows)?;
                &owned
            }
        };
        let g = term.grid();
        for i in (0..g.scrollback_len().min(extra_lines as usize)).rev() {
            out.push(scrollback_line(g, i));
        }
    }
    push_rows(&mut out, &frame);
    let cursor = Some((frame.cursor_col, frame.cursor_row));
    Ok(Screen { text: out.join("\n"), cols: frame.cols, rows: frame.rows, cursor })
}

/// What pane `sid`'s published frame shows, never a replay of its
/// record: None when nothing is published, when the person has the
/// pane scrolled back, or, with `wait` false, when a publish is under
/// way.  For a look repeated on every scan, where a replay would cost a
/// headless terminal each time.
pub fn live_screen(sid: u64, wait: bool) -> std::io::Result<Option<String>> {
    let entry = marspot_term::session_registry::read_session_entry(sid)?;
    Ok(live_frame(&entry, wait)?.map(|frame| {
        let mut out = Vec::new();
        push_rows(&mut out, &frame);
        out.join("\n")
    }))
}

/// The sequence of pane `sid`'s published frame, which moves with every
/// publish: a look that saw this sequence has nothing new to see.  None
/// when the session names no region of its own.
pub fn frame_seq(sid: u64) -> std::io::Result<Option<u64>> {
    let entry = marspot_term::session_registry::read_session_entry(sid)?;
    let Some(regions) = marspot_term::grid_shm::SessionRegions::of_entry(&entry) else { return Ok(None) };
    match marspot_term::grid_shm::peek(&regions) {
        Ok((seq, _)) => Ok(Some(seq)),
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => Ok(None),
        Err(e) => Err(e),
    }
}

/// The frame's rows as text after `out`, trailing blank rows dropped.
pub(super) fn push_rows(out: &mut Vec<String>, frame: &marspot_term::grid_shm::Frame) {
    let grid = grid_of(frame);
    for row in 0..grid.rows() {
        out.push(row_text_of(&grid, row, 0, |c| grid.cell(c, row)));
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
}
