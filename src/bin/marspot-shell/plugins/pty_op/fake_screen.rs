//! The fake pane's input and screen.  Whether its program is at its
//! input box is read by the production reader, [`input_box::box_up`],
//! off bytes: the recorded ones a program was drawn from, or the text
//! screen drawn with the cursor where a program leaves it.

use super::*;

pub(in crate::plugins) struct FakeIo(pub(in crate::plugins) Arc<FakeState>);
impl PtyIo for FakeIo {
    fn send(&self, _sid: u64, bytes: &[u8]) -> std::io::Result<()> {
        self.0.sent.lock().unwrap().push(bytes.to_vec());
        Ok(())
    }
    fn hold(&self, _sid: u64, on: bool) -> std::io::Result<()> {
        self.0.holds.lock().unwrap().push(on);
        Ok(())
    }
    fn paste(&self, _sid: u64, text: &str) -> std::io::Result<()> {
        self.0.pasted.lock().unwrap().push(text.to_string());
        Ok(())
    }
    fn program_input(&self, _sid: u64, what: Typed<'_>) -> std::io::Result<()> {
        self.0.programs.lock().unwrap().push(format!("{what:?}"));
        Ok(())
    }
    fn reset_mouse_reporting(&self, sid: u64) -> std::io::Result<()> {
        self.0.mouse_resets.lock().unwrap().push(sid);
        Ok(())
    }
}

impl FakeState {
    /// The program draws `bytes`, recorded on a pane of this size, and
    /// goes still; `None`: it draws text screens again.
    pub(in crate::plugins) fn draws(&self, recorded: Option<(&'static [u8], u16, u16)>) {
        *self.replayed.lock().unwrap() =
            recorded.map(|(b, cols, rows)| super::screen_of(b, cols, rows));
        *self.drawn.lock().unwrap() = recorded;
    }
}

/// [`OpEnv::input_box_up`] for the fake pane.
pub(super) fn box_up(env: &FakeEnv, sid: u64, span: Option<(u64, u64)>) -> Option<bool> {
    if let Some((bytes, cols, rows)) = *env.state.drawn.lock().unwrap() {
        return Some(input_box::box_up(bytes, cols, rows));
    }
    let screen = match span {
        Some((from, to)) => env.pane_screen_of_span(sid, from, to),
        None => env.pane_screen(sid),
    }?;
    let rows = screen.lines().count() as u16 + 2;
    Some(input_box::box_up(&drawn(&screen), 120, rows.max(24)))
}

/// `screen` as a program draws it: its rows, then the cursor where the
/// program reads input, after the prompt on the last row that starts
/// with one (an input box's, or a question's selected choice), else
/// under the last row.
fn drawn(screen: &str) -> Vec<u8> {
    let rows: Vec<&str> = screen.lines().collect();
    let mut out = format!("\x1b[H\x1b[2J{}", rows.join("\r\n")).into_bytes();
    let prompt = |c: char| matches!(c, '\u{276f}' | '\u{203a}' | '>');
    let starts = |r: &str| {
        r.trim_start()
            .trim_start_matches(['│', '┃', '|'])
            .trim_start()
            .starts_with(prompt)
    };
    if let Some(at) = rows.iter().rposition(|r| starts(r)) {
        let col = rows[at].chars().position(prompt).unwrap_or(0) + 3;
        out.extend(format!("\x1b[{};{col}H", at + 1).as_bytes());
    } else {
        out.extend(b"\r\n");
    }
    out
}
