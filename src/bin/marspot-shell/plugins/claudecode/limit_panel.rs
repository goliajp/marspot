//! The panel claude (2.1.339 on) opens at the bottom of a pane when
//! its account hits a usage limit:
//!
//! ```text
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
/// What the run says when the panel is not up when it first looks.
pub(in crate::plugins) const NOT_UP: &str = "the usage-limit panel is not up; nothing to close";
/// The whole close: Esc, its redraw, a second look, Enter, its redraw.
const CLOSE_WITHIN: Duration = Duration::from_secs(8);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::plugins) struct Panel {
    /// The option the cursor `❯` is on, when a row shows it.
    pub cursor: Option<u8>,
    /// The number of the option that stops and waits.
    pub stop: u8,
    /// The last limit line above the panel, when the screen shows one.
    pub limit: Option<String>,
}

impl Panel {
    /// The refusal the panel stands for, first seen at `at`.  A panel
    /// whose limit line has scrolled away is taken as the account's week.
    pub(in crate::plugins) fn refusal(&self, at: i64) -> Refusal {
        let read = self.limit.as_deref().and_then(|l| screen_refusal(l, at));
        read.unwrap_or(Refusal { at, model: String::new(), logged_out: false, window: Window::Week })
    }
}

/// The limit panel, when the screen ends with it: its title, a stop
/// option under it and its hint as the bottom rows.  Anything under the
/// hint (an input box) makes the lines above it conversation text.
pub(in crate::plugins) fn panel(screen: &str) -> Option<Panel> {
    let rows: Vec<&str> = screen.lines().map(str::trim).filter(|r| !r.is_empty()).collect();
    // the hint may wrap: its tail rows are pieces of it
    let tail = rows.iter().rev().take_while(|r| !r.starts_with("Enter to") && HINT.contains(**r)).count();
    let hint = rows.len().checked_sub(tail + 1)?;
    if tail > 1 || !rows[hint].starts_with("Enter to confirm") {
        return None;
    }
    let title = rows[..hint].iter().rposition(|r| *r == TITLE)?;
    if hint - title > MAX_ROWS {
        return None;
    }
    let options: Vec<(u8, bool, &str)> = rows[title + 1..hint].iter().filter_map(|r| option(r)).collect();
    let stop = options.iter().find(|o| o.2.starts_with(STOP))?.0;
    let cursor = options.iter().find(|o| o.1).map(|o| o.0);
    let limit = rows[..title].iter().rev().find(|r| r.contains("You've hit your") || r.contains("You've reached your"));
    Some(Panel { cursor, stop, limit: limit.map(|r| r.to_string()) })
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

/// What the close presses on a still screen: Esc once; with the panel
/// still up a while after it, Enter once if the cursor is on the stop
/// option; anything else is left to the person.
pub(in crate::plugins) fn look() -> LookFn {
    // (esc sent, enter sent)
    let sent = Mutex::new((false, false));
    Arc::new(move |screen: &str, since_key: Option<Duration>| {
        let mut sent = sent.lock().unwrap();
        let Some(p) = panel(screen) else {
            // closed by a key of this run, or never up when it looked
            return if sent.0 { Answer::Nothing } else { Answer::Stop(NOT_UP.into()) };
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

/// Before the switch of pane `sid` to `next` is queued: when the
/// panel is up, the run that closes it is queued first.
pub(super) fn close_first(host: &dyn PluginHost, sid: u64, next: u8) {
    let Some(p) = marspot::pane_read::screen(sid, 0).ok().as_deref().and_then(panel) else { return };
    let cursor = p.cursor.map_or("unknown".to_string(), |c| c.to_string());
    let line = format!("pane {sid}: claude's usage-limit panel is up, cursor on option {cursor}; closing it before the switch to P{next}");
    host.log(LogLevel::Info, "limit_panel.closing", &line);
    if let Err(e) = host.submit_pty_op(sid, close_op(next)) {
        host.log(LogLevel::Warn, "limit_panel.submit_failed", &format!("pane {sid}: {e}"));
    }
}

/// The panels the scan has seen, as refusals: per pane, the claude that
/// showed one and what it stands for.  Kept while that claude runs, as
/// a transcript's refusal is; bounded by the panes.
#[derive(Debug, Default)]
pub(super) struct Panels {
    seen: IdMap<u64, (ProcId, Refusal)>,
}

impl Panels {
    /// The refusal of pane `sid`'s claude: `own` when its transcript has
    /// one, else a panel it showed.  The screen is read only when the
    /// claude is not working and no run holds the pane: a held pane's
    /// frame may still be the claude a switch replaced.
    pub(super) fn or_shown(&mut self, own: Option<Refusal>, sid: u64, claude: ProcId, working: bool, log: &mut Vec<(LogLevel, &'static str, String)>) -> Option<Refusal> {
        if own.is_some() {
            return own;
        }
        let look = !working && pty_op::locks::held_since(sid).is_none() && self.seen.get(&sid).is_none_or(|(id, _)| *id != claude);
        let screen = look.then(|| marspot::pane_read::screen(sid, 0).ok()).flatten();
        let (r, new) = self.saw(sid, claude, screen.as_deref(), super::rooms::unix_now());
        if let Some(p) = new {
            let line = format!("sid={sid} pid={} claude's usage-limit panel is up (cursor on {:?}): its account is out", claude.pid, p.cursor);
            log.push((LogLevel::Info, "limit_panel.seen", line));
        }
        r
    }

    /// What pane `sid`'s claude `claude` showed, `screen` when read, at
    /// `now`: its refusal, and the panel when first seen now.
    pub(super) fn saw(&mut self, sid: u64, claude: ProcId, screen: Option<&str>, now: i64) -> (Option<Refusal>, Option<Panel>) {
        if self.seen.get(&sid).is_some_and(|(id, _)| *id != claude) {
            self.seen.remove(&sid);
        }
        let mut new = None;
        if !self.seen.contains_key(&sid)
            && let Some(p) = screen.and_then(panel)
        {
            self.seen.insert(sid, (claude, p.refusal(now)));
            new = Some(p);
        }
        (self.seen.get(&sid).map(|(_, r)| r.clone()), new)
    }

    pub(super) fn retain(&mut self, live: impl Fn(u64) -> bool) {
        self.seen.retain(|sid, _| live(*sid));
    }
}
