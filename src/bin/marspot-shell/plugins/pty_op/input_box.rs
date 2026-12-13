//! [`StepKind::AtInputBox`]: nothing is typed into a program that is
//! not at its input box.
//!
//! A program that has drawn and gone still may be at a question rather
//! than at its input box: claude resuming a session another account
//! started asks which account to go on as, its cursor on "Exit Claude
//! Code", and a paste followed by Enter there chose that (2026-12-14:
//! four panes handed from codex to claude dropped to the shell).  This
//! step stands before every write the run makes into the program: the
//! box must be up, or the run ends failed, with nothing typed, the pane
//! unlocked and a note naming what to answer by hand.
//!
//! The box is the one the cursor is in, read off the grid
//! ([`marspot::pane_read::input_box::box_at`]): a question takes the
//! cursor to its choices, and a conversation that quotes an input box
//! does not hold the cursor in the quote.  Gemini CLI's box has neither
//! rules nor sides and is read here (see [`shaded_box_at`]).

use std::time::Duration;

use marspot_term::grid::Grid;

use super::{LogLevel, NoteFn, OpRunner, PaneSessionHost, Step, StepKind};

/// Output a held pane's screen is rebuilt from at most: the tail of the
/// output since the line.  A full-screen program's frame since the line
/// is tens of KB; a program that prints a long history into the
/// scrollback first leaves its box in the last part of it.
pub const REPLAY_MAX: u64 = 1024 * 1024;

impl Step {
    /// Fail the run here unless the pane's program is at its input box;
    /// `note` says what the screen shows instead.
    pub fn at_input_box(note: NoteFn) -> Self {
        Self {
            kind: StepKind::AtInputBox { note },
            timeout: Some(Duration::from_secs(5)),
            proceed_on_timeout: false,
            at_shell: None,
            label: "at_input_box",
        }
    }
}

impl OpRunner {
    /// One tick of [`StepKind::AtInputBox`]: decided at once.
    pub(super) fn at_input_box(
        &mut self,
        host: &dyn PaneSessionHost,
        label: &'static str,
        note: &NoteFn,
    ) -> bool {
        let sid = host.shelld_session_id();
        let len = self.env.output_len(sid);
        let span = self
            .op
            .hold_screen
            .then(|| (self.line_start().max(len.saturating_sub(REPLAY_MAX)), len));
        let up = self.env.input_box_up(sid, span);
        if up == Some(true) {
            host.log(
                LogLevel::Info,
                &format!("{}.input_box", self.op.name),
                &format!("pane {sid} step={label}: the input box is up"),
            );
            return true;
        }
        // the note reads the same output the verdict did
        let screen = match span {
            Some((from, to)) => self.env.pane_screen_of_span(sid, from, to),
            None => self.env.pane_screen(sid),
        };
        let err = note(screen.as_deref());
        let seen = if up.is_none() {
            "the screen could not be read"
        } else {
            "no input box"
        };
        host.log(
            LogLevel::Warn,
            &format!("{}.no_input_box", self.op.name),
            &format!("pane {sid} step={label}: {seen}; nothing typed"),
        );
        self.stop_on_dialog(host, err)
    }
}

/// Whether `bytes`, drawn on a blank terminal of this size, leave the
/// cursor in an agent's input box.
pub(in crate::plugins) fn box_up(bytes: &[u8], cols: u16, rows: u16) -> bool {
    let mut term = marspot_term::terminal::Terminal::new(cols.max(1), rows.max(1));
    term.feed(bytes);
    let grid = term.grid();
    marspot::pane_read::input_box::box_at(grid).is_some() || shaded_box_at(grid)
}

/// Whether the cursor is in Gemini CLI's input box: a row of lower half
/// blocks over its `>` prompt, a row of upper half blocks under its last
/// line.  Its questions are drawn in boxes of rules with the cursor left
/// under them.
fn shaded_box_at(grid: &Grid) -> bool {
    let text = |r: u16| -> String {
        let row: String = (0..grid.cols())
            .map(|c| grid.cell(c, r).ch)
            .filter(|&ch| ch != '\0')
            .collect();
        row.trim().to_string()
    };
    let edge = |r: u16, half: char| {
        let t = text(r);
        !t.is_empty() && t.chars().all(|ch| ch == half)
    };
    // up from the cursor to the prompt; an edge on the way means the
    // cursor is outside the box
    let (_, mut row) = grid.cursor();
    while !text(row).starts_with('>') {
        if row == 0 || edge(row, '\u{2584}') || edge(row, '\u{2580}') {
            return false;
        }
        row -= 1;
    }
    row > 0 && edge(row - 1, '\u{2584}') && (row + 1..grid.rows()).any(|r| edge(r, '\u{2580}'))
}
