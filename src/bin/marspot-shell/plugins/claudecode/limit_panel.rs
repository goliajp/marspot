//! The panel claude (2.1.339 on) opens at the bottom of a pane when
//! its account hits a usage limit:
//!
//! ```text
//!   ⎿ You've hit your weekly limit · resets Dec 14 at 6am (Asia/Tokyo)
//!   …
//!   What do you want to do?
//!
//!  ❯ 1. Stop and wait for limit to reset
//!    2. Wait here, then continue automatically at Dec 14 at 6am
//!    3. Switch to usage credits
//!
//!   Enter to confirm · Esc to cancel
//! ```
//!
//! It says the pane's account is out, so the scan counts it as a
//! refusal when the transcript has none.  A switch closes it before it
//! takes the pane: Esc, its cancel, and Enter only with the cursor on
//! the stop option; the other options are never entered (one spends
//! paid credits).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use marspot_proc::ProcId;
use marspot_term::id_hash::IdMap;

use super::CcActivity;
use super::limit_reset::{reset_at, reset_text};
use super::model::short_model;
use super::refusal::{Refusal, Window, screen_refusal};
use crate::plugins::pty_op::{self, answer::{Answer, Answerer, LookFn}};
use crate::plugins::{LogLevel, PluginHost};

const TITLE: &str = "What do you want to do?";
/// The stop option's words that fit a row however narrow the pane.
const STOP: &str = "Stop and wait for limit";
const HINT: &str = "Enter to confirm · Esc to cancel";
/// Rows from the title to the hint: a narrow pane wraps the options.
const MAX_ROWS: usize = 16;

/// How long the pane is still before the panel op reads it.
const STILL: Duration = Duration::from_millis(500);
/// How long after Esc a panel still up is looked at again before Enter.
const AFTER_ESC: Duration = Duration::from_millis(1500);
/// The whole close: Esc, its redraw, a second look, Enter, its redraw.
const CLOSE_WITHIN: Duration = Duration::from_secs(8);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::plugins) struct Panel {
    /// The option the cursor `❯` is on, when exactly one row shows it
    /// and the options are numbered 1, 2, … in order.
    pub cursor: Option<u8>,
    /// The number of the option that stops and waits.
    pub stop: u8,
    /// The result line `⎿` nearest above the panel, its wrapped rows
    /// joined, when it words a limit.
    pub limit: Option<String>,
    /// When the limit resets, as the limit line or the wait option
    /// words it: `Dec 14 at 6am`.
    pub reset: Option<String>,
}

impl Panel {
    /// The refusal the panel stands for, first seen at `at` on a pane
    /// running `model`.  None when the reset it names has passed: a
    /// panel left up since then, read after a restart, is no news.  A
    /// limit line that cannot be read refuses only the pane's model:
    /// the panel says this pane's requests are refused, not which of the
    /// account's windows ran out, and the next pane on another model
    /// that is refused writes its own refusal.
    pub(in crate::plugins) fn refusal(&self, at: i64, model: Option<&str>) -> Option<Refusal> {
        if self.reset.as_deref().and_then(|r| reset_at(r, at)).is_some_and(|t| t <= at) {
            return None;
        }
        if let Some(r) = self.limit.as_deref().and_then(|l| screen_refusal(l, at)) {
            return Some(r);
        }
        let model = model.map(short_model).filter(|m| !m.is_empty())?;
        Some(Refusal { at, model, logged_out: false, window: Window::Week })
    }
}

/// The limit panel, when the screen ends with it: its title, a stop
/// option under it and its hint as the bottom rows.  Anything under the
/// hint (an input box) makes the lines above it conversation text.
pub(in crate::plugins) fn panel(screen: &str) -> Option<Panel> {
    let lines: Vec<&str> = screen.lines().map(str::trim).collect();
    let rows: Vec<usize> = (0..lines.len()).filter(|i| !lines[*i].is_empty()).collect();
    // the hint may wrap: its tail rows are pieces of it
    let tail = rows.iter().rev().take_while(|r| !lines[**r].starts_with("Enter to") && HINT.contains(lines[**r])).count();
    let hint = rows.len().checked_sub(tail + 1)?;
    if tail > 1 || !lines[rows[hint]].starts_with("Enter to confirm") {
        return None;
    }
    let title = rows[..hint].iter().rposition(|r| lines[*r] == TITLE)?;
    if hint - title > MAX_ROWS {
        return None;
    }
    let options = options(rows[title + 1..hint].iter().map(|r| lines[*r]));
    let stop = options.iter().find(|o| o.2.starts_with(STOP))?.0;
    let in_order = options.iter().enumerate().all(|(i, o)| usize::from(o.0) == i + 1);
    let mut on = options.iter().filter(|o| o.1);
    let cursor = match (on.next(), on.next()) {
        (Some(o), None) if in_order => Some(o.0),
        _ => None,
    };
    let limit = limit_line(&lines[..rows[title]]);
    let reset = limit.iter().chain(options.iter().map(|o| &o.2)).find_map(|t| reset_text(t)).map(str::to_string);
    Some(Panel { cursor, stop, limit, reset })
}

/// The options under the title, each with the rows it wrapped onto
/// joined to it: number, whether the cursor is on it, and its text.
fn options<'a>(rows: impl Iterator<Item = &'a str>) -> Vec<(u8, bool, String)> {
    let mut out: Vec<(u8, bool, String)> = Vec::new();
    for row in rows {
        match (option(row), out.last_mut()) {
            (Some((n, here, t)), _) => out.push((n, here, t.to_string())),
            (None, Some(o)) => {
                o.2.push(' ');
                o.2.push_str(row);
            }
            (None, None) => {}
        }
    }
    out
}

/// `❯ 1. Stop and wait…` or `2. Wait here…`: the number, whether the
/// cursor is on it, and its text.
fn option(row: &str) -> Option<(u8, bool, &str)> {
    let (here, t) = match row.strip_prefix('❯') {
        Some(rest) => (true, rest.trim_start()),
        None => (false, row),
    };
    let digits = t.bytes().take_while(u8::is_ascii_digit).count();
    let n = t[..digits].parse().ok()?;
    Some((n, here, t[digits..].strip_prefix(". ")?))
}

/// The result line `⎿` nearest above the panel, with the rows it
/// wrapped onto, when it words a limit.  Only claude's own result
/// line: a background agent's `✗ Agent … failed: … You've hit your …`
/// quotes another request, and an older result is an older refusal.
fn limit_line(above: &[&str]) -> Option<String> {
    let at = above.iter().rposition(|l| l.starts_with('⎿'))?;
    let mut line = above[at].trim_start_matches('⎿').trim().to_string();
    // a wrapped row goes on with a word, a number or the `·` before the reset
    let goes_on = |l: &&&str| l.chars().next().is_some_and(|c| c.is_alphanumeric() || c == '·' || c == '(');
    for row in above[at + 1..].iter().take_while(goes_on) {
        line.push(' ');
        line.push_str(row);
    }
    (line.contains("You've hit your") || line.contains("You've reached your")).then_some(line)
}

/// What the close presses on a still screen: Esc once; with the panel
/// still up a while after it, Enter once if the cursor is on the stop
/// option; anything else is left to the person.  A panel not up when it
/// looks, closed by now or never up, ends the run with nothing sent.
pub(in crate::plugins) fn look() -> LookFn {
    // (esc sent, enter sent)
    let sent = Mutex::new((false, false));
    Arc::new(move |screen: &str, since_key: Option<Duration>| {
        let mut sent = sent.lock().unwrap();
        let Some(p) = panel(screen) else {
            // closed by a key of this run, which the pane drew; or not up
            // when it first looks, on a pane that may draw nothing more
            return if sent.0 { Answer::Nothing } else { Answer::Done("the usage-limit panel is not up; nothing to close".into()) };
        };
        let cursor = p.cursor.map_or("unknown".to_string(), |c| c.to_string());
        match *sent {
            (false, _) => {
                sent.0 = true;
                Answer::Press(b"\x1b", format!("usage-limit panel, cursor on option {cursor}: Esc"))
            }
            _ if since_key.is_some_and(|t| t < AFTER_ESC) => Answer::Again(AFTER_ESC),
            (true, false) if p.cursor == Some(p.stop) => {
                sent.1 = true;
                Answer::Press(b"\r", format!("usage-limit panel still up after Esc, cursor on option {cursor} (stop and wait): Enter"))
            }
            (true, false) => Answer::Stop(format!(
                "the usage-limit panel is still up after Esc with the cursor on option {cursor}, not its stop option {}; not entering it",
                p.stop
            )),
            (true, true) => Answer::Stop("the usage-limit panel is still up after Esc and Enter on its stop option".into()),
        }
    })
}

/// The run that closes the panel, under the pane's input lock, before
/// the switch to `next` takes the pane.  A panel gone before it looks
/// ends it at once, with nothing sent; the switch after it runs either
/// way.
pub(in crate::plugins) fn close_op(next: u8) -> pty_op::PtyOp {
    pty_op::PtyOp::new("cc.limit_panel")
        .badge(format!("→ P{next}"))
        .answering(Answerer::new(look()))
        .step(pty_op::Step::await_quiet(STILL).timeout(CLOSE_WITHIN).named("close_limit_panel"))
}

/// Before the switch of pane `sid` to `next` is queued: when the panel
/// is up, or the live screen cannot be read without waiting (a publish
/// under way, the pane scrolled back), the run that closes it is queued
/// first; it reads the screen again itself.  A pane with no session
/// entry or region to read gets none: the run would read nothing either.
/// On the main thread: the read never waits on a publish or replays.
pub(super) fn close_first(host: &dyn PluginHost, sid: u64, next: u8) {
    let line = match marspot::pane_read::live_screen(sid, false) {
        Ok(Some(screen)) => match panel(&screen) {
            Some(p) => format!("cursor on option {}; closing it", p.cursor.map_or("unknown".to_string(), |c| c.to_string())),
            None => return,
        },
        Ok(None) => "live screen not readable now; the closing run looks for it".to_string(),
        Err(e) => {
            host.log(LogLevel::Debug, "limit_panel.unread", &format!("pane {sid}: screen not readable before the switch to P{next}: {e}"));
            return;
        }
    };
    host.log(LogLevel::Info, "limit_panel.closing", &format!("pane {sid}: usage-limit panel before the switch to P{next}: {line}"));
    if let Err(e) = host.submit_pty_op(sid, close_op(next)) {
        host.log(LogLevel::Warn, "limit_panel.submit_failed", &format!("pane {sid}: {e}"));
    }
}

/// What one look at a pane's live frame found: the frame's sequence,
/// and its text when it was the live screen.
pub(super) type Looked = Option<(u64, Option<String>)>;

/// The panels the scan has seen, as refusals: per pane, the claude that
/// showed one and what it stands for, kept while that claude runs, as a
/// transcript's refusal is; and the frame sequence each pane was last
/// read at, so a screen that has not changed is not read again.  Both
/// bounded by the panes.
#[derive(Debug, Default)]
pub(super) struct Panels {
    seen: IdMap<u64, (ProcId, Refusal)>,
    read_at: IdMap<u64, u64>,
}

impl Panels {
    /// The refusal of pane `sid`'s claude: `own` when its transcript has
    /// one, else a panel it showed.  The screen is read only when the
    /// claude is not working and no run holds the pane: a held pane's
    /// frame may still be the claude a switch replaced.
    pub(super) fn or_shown(&mut self, own: Option<Refusal>, sid: u64, claude: ProcId, activity: Option<&CcActivity>, model: Option<&str>, log: &mut Vec<(LogLevel, &'static str, String)>) -> Option<Refusal> {
        if own.is_some() {
            return own;
        }
        let look = !matches!(activity, Some(CcActivity::Working)) && pty_op::locks::held_since(sid).is_none();
        self.shown(sid, claude, look, model, super::rooms::unix_now(), |seq| live_if_changed(sid, seq), log)
    }

    /// The refusal a panel pane `sid`'s claude showed stands for: one
    /// already seen, else, with `look`, what `read` finds at `now` when
    /// given the sequence the pane was last read at.
    pub(super) fn shown(&mut self, sid: u64, claude: ProcId, look: bool, model: Option<&str>, now: i64, read: impl FnOnce(Option<u64>) -> Looked, log: &mut Vec<(LogLevel, &'static str, String)>) -> Option<Refusal> {
        if self.seen.get(&sid).is_some_and(|(id, _)| *id != claude) {
            self.seen.remove(&sid);
        }
        if let Some((_, r)) = self.seen.get(&sid) {
            return Some(r.clone());
        }
        if !look {
            return None;
        }
        let (seq, screen) = read(self.read_at.get(&sid).copied())?;
        self.read_at.insert(sid, seq);
        let p = screen.as_deref().and_then(panel)?;
        let Some(r) = p.refusal(now, model) else {
            let why = format!("sid={sid} pid={} claude's usage-limit panel is up but counts as no refusal: reset {:?}, limit line {:?}, model {model:?}", claude.pid, p.reset, p.limit);
            log.push((LogLevel::Info, "limit_panel.not_refused", why));
            return None;
        };
        let line = format!("sid={sid} pid={} claude's usage-limit panel is up (cursor on {:?}): refused {:?} {:?}", claude.pid, p.cursor, r.model, r.window);
        log.push((LogLevel::Info, "limit_panel.seen", line));
        self.seen.insert(sid, (claude, r.clone()));
        Some(r)
    }

    pub(super) fn retain(&mut self, live: impl Fn(u64) -> bool) {
        self.seen.retain(|sid, _| live(*sid));
        self.read_at.retain(|sid, _| live(*sid));
    }
}

/// Pane `sid`'s live frame, unless its sequence is still `seen`.
fn live_if_changed(sid: u64, seen: Option<u64>) -> Looked {
    let seq = marspot::pane_read::frame_seq(sid).ok().flatten()?;
    if seen == Some(seq) {
        return None;
    }
    Some((seq, marspot::pane_read::live_screen(sid, true).ok().flatten()))
}
