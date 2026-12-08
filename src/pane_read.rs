//! Reading a pane — the other half of talking to one.
//!
//! Nothing has to be subscribed to, buffered or streamed: L3 already
//! appends every byte a pane's PTY produces to that session's bytelog,
//! so the record is on disk, complete, and someone else's problem to
//! keep bounded.  Reading is therefore a thing you do *when you need
//! to*, not a pipe you hold open.
//!
//! What comes back is the pane as a person would see it, not the raw
//! stream.  Raw output is escape sequences, cursor moves and repaints —
//! a `claude` pane rewrites the same rows hundreds of times a second,
//! so "the last 4 KB of output" is meaningless while "what is on the
//! screen" is exactly the question.  The way to turn one into the other
//! is a terminal emulator, and marspot is one: replay the tail through
//! a headless [`Terminal`] of the pane's own size and read the grid.
//!
//! The visible screen comes from the frame the session publishes, which
//! is the screen itself. Replaying the tail of the bytelog through a
//! headless [`Terminal`] is kept for what the frame does not hold:
//! lines that have scrolled off the top, and the live screen while the
//! person has the pane scrolled back. A replay can be wrong about the
//! live screen -- a full-screen program draws later frames with
//! relative cursor moves against a screen the replay never saw -- which
//! is why it is not the first choice.

pub mod input_box;
mod screen;
pub mod slash_model;

use input_box::{box_of, composer_of};
pub use screen::{Screen, frame_seq, live_screen, screen, screen_shaped, screen_with};
use marspot_term::terminal::Terminal;

/// How much of the tail to replay.
///
/// Big enough to hold several full repaints of a large window (a
/// 200×50 pane repainting with colour runs ~40 KB), small enough that
/// reading a pane is a millisecond.  The floor on usefulness is a
/// program that draws once and then sits there — with less tail than
/// its last full paint, the top of the screen comes back blank.
pub const REPLAY_TAIL: u64 = 512 * 1024;

/// What a pane's screen says right now.
///
/// `extra_lines` asks for that many lines of what has already scrolled
/// off the top, which the replay still has: 0 gives the visible screen.
pub fn screen_text(
    session_dir: &std::path::Path,
    cols: u16,
    rows: u16,
    extra_lines: u16,
) -> std::io::Result<String> {
    let bytes = marspot_term::bytelog::tail(session_dir, REPLAY_TAIL)?;
    let mut term = Terminal::new(cols.max(1), rows.max(1));
    term.feed(&bytes);
    Ok(render(&term, extra_lines))
}

/// What has been typed into an agent's input box and not sent, if
/// anything.
///
/// Read off the grid rather than its text, because the text cannot
/// tell apart things the person can: messages already sent carry the
/// same prompt glyph as the box, Claude Code's agent list can put one
/// below it, and the program's own suggestion or placeholder is drawn
/// *in* the box.  So the box is found from the cursor, dim cells in it
/// are the program's, and every row of it is read, not just the first.
pub fn composer_text(
    session_dir: &std::path::Path,
    cols: u16,
    rows: u16,
) -> std::io::Result<Option<String>> {
    let bytes = marspot_term::bytelog::tail(session_dir, REPLAY_TAIL)?;
    let mut term = Terminal::new(cols.max(1), rows.max(1));
    term.feed(&bytes);
    Ok(composer_of(term.grid()))
}

/// A terminal the tail of pane `sid`'s record was replayed into, at
/// `cols` x `rows`: what to show for a session that is running while
/// no frame of it can be read.  Not exact for a full-screen program.
pub fn replayed(sid: u64, cols: u16, rows: u16) -> std::io::Result<Terminal> {
    let bytes = marspot_term::bytelog::tail(&session_dir_of(sid), REPLAY_TAIL)?;
    let mut term = Terminal::new(cols.max(1), rows.max(1));
    term.feed(&bytes);
    Ok(term)
}

/// What is typed and unsent in pane `sid`'s input box -- see
/// [`composer_text`] for how the box is found.
///
/// A cluster whose text did not arrive with the frame (a session from
/// before clusters were published, or a table that overflowed) makes the
/// answer `None`: handing back a placeholder in place of what the person
/// typed is worse than handing back nothing.
pub fn composer(sid: u64) -> std::io::Result<Option<String>> {
    let entry = marspot_term::session_registry::read_session_entry(sid)?;
    let Some(frame) = live_frame(&entry, true)? else {
        return composer_text(&session_dir_of(sid), entry.cols, entry.rows);
    };
    Ok(composer_in_frame(&frame))
}

/// What pane `sid`'s input box holds, when one is on its live screen:
/// `Some("")` for a box with nothing typed in it, None when no box is
/// shown, the pane is scrolled back, or what is typed cannot be read
/// exactly.  For a caller about to type into the pane, which may only
/// do so into an empty box.
pub fn composer_box(sid: u64) -> std::io::Result<Option<String>> {
    composer_box_within(sid, true)
}

/// [`composer_box`] that does not wait for a publish under way, for the
/// shell's main thread: None then, and it looks again on its next tick.
pub fn composer_box_now(sid: u64) -> std::io::Result<Option<String>> {
    composer_box_within(sid, false)
}

fn composer_box_within(sid: u64, wait: bool) -> std::io::Result<Option<String>> {
    let entry = marspot_term::session_registry::read_session_entry(sid)?;
    let frame = live_frame(&entry, wait)?;
    Ok(frame.and_then(|f| box_of(&grid_of(&f))).filter(|t| !t.contains(marspot_term::grid::UNKNOWN_CLUSTER)))
}

fn composer_in_frame(frame: &marspot_term::grid_shm::Frame) -> Option<String> {
    composer_of(&grid_of(frame)).filter(|t| !t.contains(marspot_term::grid::UNKNOWN_CLUSTER))
}

/// The published frame, when it is the live screen. `None` when the
/// session names no region, when the region under that name is not
/// this session's, when nothing is published yet, or when the person
/// has scrolled the pane back and the frame is the history they are
/// looking at.
fn live_frame(
    entry: &marspot_term::session_registry::SessionEntry,
    wait: bool,
) -> std::io::Result<Option<marspot_term::grid_shm::Frame>> {
    let Some(regions) = marspot_term::grid_shm::SessionRegions::of_entry(entry) else {
        return Ok(None);
    };
    let frame = if wait { marspot_term::grid_shm::peek_frame(&regions) } else { marspot_term::grid_shm::peek_frame_now(&regions) };
    match frame {
        Ok(frame) => Ok(frame.filter(|f| f.view_offset == 0)),
        // another session's region: this one's screen is in its record
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => Ok(None),
        Err(e) => Err(e),
    }
}

/// Where pane `sid`'s byte log is kept.
fn session_dir_of(sid: u64) -> std::path::PathBuf {
    marspot_term::paths::sessions_dir().join(sid.to_string())
}

/// A grid holding the frame's cells and cursor, so the readers written
/// for a replayed grid read a published one the same way.
fn grid_of(frame: &marspot_term::grid_shm::Frame) -> marspot_term::grid::Grid {
    let mut grid = marspot_term::grid::Grid::new(frame.cols, frame.rows);
    for (i, cell) in frame.cells.iter().enumerate() {
        let (col, row) = ((i % frame.cols as usize) as u16, (i / frame.cols as usize) as u16);
        grid.set_cell(col, row, *cell);
    }
    grid.mirror_clusters(frame.clusters.iter().map(|(c, r, t)| (*c, *r, t.as_str())));
    grid.set_cursor(frame.cursor_col, frame.cursor_row);
    grid
}

/// The grid as text: `extra_lines` of scrollback, then the screen,
/// with trailing blank lines dropped.
fn render(term: &Terminal, extra_lines: u16) -> String {
    let grid = term.grid();
    let mut out: Vec<String> = Vec::new();
    let history = grid.scrollback_len().min(extra_lines as usize);
    for i in (0..history).rev() {
        out.push(scrollback_line(grid, i));
    }
    for row in 0..grid.rows() {
        out.push(row_text_of(grid, row, 0, |c| grid.cell(c, row)));
    }
    while out.last().is_some_and(|l| l.is_empty()) {
        out.pop();
    }
    out.join("\n")
}

/// One line of scrollback, `back` rows above the screen.
fn scrollback_line(grid: &marspot_term::grid::Grid, back: usize) -> String {
    // `cell_at_view` counts rows up from the live screen, so a
    // viewport row of 0 with an offset of `back + 1` is the line that
    // scrolled off `back` rows ago.
    let off = (back + 1).min(u16::MAX as usize) as u16;
    row_text_of(grid, 0, off, |c| grid.cell_at_view(off, c, 0))
}

/// One row as text, minus the grid's own bookkeeping.
///
/// A wide character occupies two cells and the second holds NUL as a
/// sentinel — it is a *layout* fact, not a character.  Collected
/// verbatim it lands in the middle of every CJK word: `继\0续`, which
/// a terminal swallows into a space so the damage is invisible until
/// something tries to match on the text.  And something does: the
/// autorun policy reads this.
/// One row as text.
///
/// Takes the cell rather than its `ch`, because a cell holding a
/// grapheme cluster keeps the text in the grid's pool and its `ch` is
/// the pool index — printing that would put a plane-15 codepoint in
/// what a person reads.
fn row_text_of(
    grid: &marspot_term::grid::Grid,
    viewport_row: u16,
    view_offset: u16,
    cell: impl Fn(u16) -> marspot_term::grid::Cell,
) -> String {
    let mut out = String::with_capacity(grid.cols() as usize);
    let mut row_clusters = Vec::new();
    grid.row_clusters_at_view(view_offset, viewport_row, &mut row_clusters);
    for c in 0..grid.cols() {
        let cell = cell(c);
        // NUL is the wide glyph's trailing half.
        if cell.ch == '\0' {
            continue;
        }
        match grid
            .cluster_text(&cell)
            .or_else(|| marspot_term::grid::cluster_in_row(&row_clusters, c))
        {
            Some(text) => out.push_str(text),
            None => out.push(cell.ch),
        }
    }
    out.trim_end().to_string()
}

#[cfg(test)]
mod frame_tests;

#[cfg(test)]
mod tests;
