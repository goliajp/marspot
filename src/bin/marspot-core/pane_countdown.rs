//! A countdown over a pane before the shell moves it to another account
//! unasked: `PaneCountdown` puts a card up counting the seconds down,
//! `PaneCountdownEnd` (or a lock on the pane, `PaneBusy`) takes it down.
//!
//! The person stays where they are with `c` (no modifier, nothing being
//! composed, the pane in use) or a click on the card; either is said to
//! the shell as `CountdownCancel` and the card comes down at once.  The
//! `c` and its release go nowhere else.  Every other input goes to the
//! pane as always, and a key starts the count over here as it does in
//! the shell, never past the latest end the shell gave.  Each count is
//! answered with `CountdownShown`, so the shell knows it was drawn.
//!
//! Nothing ticks for it: while a card is on the screen the loop's wait
//! includes its next whole second, and otherwise only the moment the
//! card would come down by itself, `GRACE` after its end, should the
//! shell never say.  Its text is made again only when its second turns.

use std::collections::HashMap;
use std::time::Duration;

use marspot::input::{KeyState, LogicalKey};
use marspot::shell_proto::{encode_countdown_cancel, encode_countdown_shown, CancelBy, PaneCountdown};
use marspot::ui::components::pane_countdown::{countdown_text, secs_left};

use super::pane_busy::now_ms;
use super::*;
use crate::pane_control::Route;

/// How long a card stays up after its count ended, waiting for the
/// shell's word.
const GRACE_MS: u64 = 10_000;

struct Count {
    c: PaneCountdown,
    /// When this core counts from: the shell's start, or a later key.
    started: u64,
    /// The seconds left as last made into `text`.
    drawn: u64,
    text: String,
}

impl Count {
    fn ends(&self) -> u64 {
        self.started + self.c.secs as u64 * 1000
    }
}

/// One entry per pane at most; a pane's entry goes with the pane.
#[derive(Default)]
pub(crate) struct Countdowns(HashMap<u64, Count>);

impl Countdowns {
    pub(crate) fn start(&mut self, sid: u64, c: PaneCountdown) {
        let started = c.started_ms;
        self.0.insert(sid, Count { c, started, drawn: u64::MAX, text: String::new() });
    }

    pub(crate) fn forget(&mut self, sid: u64) -> bool {
        self.0.remove(&sid).is_some()
    }

    pub(crate) fn has(&self, sid: u64) -> bool {
        self.0.contains_key(&sid)
    }

    /// A key reached pane `sid` at `wall`: its count starts over, but
    /// ends no later than the shell's latest.
    fn typed(&mut self, sid: u64, wall: u64) {
        let Some(n) = self.0.get_mut(&sid) else { return };
        let last_start = n.c.latest_ms.saturating_sub(n.c.secs as u64 * 1000);
        n.started = n.started.max(wall.min(last_start));
    }

    /// The card over `sid`, made again when its second turned by `wall`.
    pub(crate) fn card(&mut self, sid: u64, wall: u64) -> Option<&str> {
        let n = self.0.get_mut(&sid)?;
        let left = secs_left(n.started, n.c.secs, wall);
        if left != n.drawn {
            n.text = countdown_text(&n.c, n.started, wall);
            n.drawn = left;
        }
        Some(n.text.as_str())
    }

    /// The card over `sid` as last made; a lock's card is drawn before
    /// it, and a lock takes it down.
    pub(crate) fn text(&self, sid: u64) -> Option<&str> {
        self.0.get(&sid).filter(|n| n.drawn != u64::MAX).map(|n| n.text.as_str())
    }

    /// How long from `wall` until a card changes: its second turns
    /// (only one `shown`), or it comes down by itself.
    fn wait(&self, wall: u64, shown: impl Fn(u64) -> bool) -> Option<Duration> {
        self.0
            .iter()
            .map(|(sid, n)| {
                let gone = (n.ends() + GRACE_MS).saturating_sub(wall);
                let left = n.ends().saturating_sub(wall);
                let tick = match left % 1000 {
                    0 => 1000,
                    r => r,
                };
                if shown(*sid) && left > 0 { tick.min(gone) } else { gone }
            })
            .min()
            .map(Duration::from_millis)
    }

    /// Cards past their grace, taken down.
    fn expire(&mut self, wall: u64) -> Vec<u64> {
        let over: Vec<u64> = self.0.iter().filter(|(_, n)| wall >= n.ends() + GRACE_MS).map(|(s, _)| *s).collect();
        for sid in &over {
            self.0.remove(sid);
        }
        over
    }

    /// Whether a shown card's second turned since it was made.
    fn turned(&self, wall: u64, shown: impl Fn(u64) -> bool) -> bool {
        self.0.iter().any(|(sid, n)| shown(*sid) && secs_left(n.started, n.c.secs, wall) != n.drawn)
    }
}

impl CoreApp {
    fn countdown_render_all(&mut self) {
        self.windows.iter_mut().for_each(|w| w.needs_render = true);
    }

    /// A `PaneCountdown` from L1.
    pub(crate) fn pane_countdown_frame(&mut self, payload: &[u8]) -> Route {
        let Ok((sid, c)) = marspot::shell_proto::decode_pane_countdown(payload) else {
            lx_warn!("core.pane_countdown.malformed", "a PaneCountdown frame that does not read", len = payload.len());
            return Route::Unanswerable;
        };
        lx_event!("PANE_COUNTDOWN", "a countdown before an account move is over the pane", session = sid, secs = c.secs as u32);
        self.pending_to_shell.push((MsgType::CountdownShown, encode_countdown_shown(sid, c.started_ms)));
        self.notices.countdown.start(sid, c);
        self.countdown_render_all();
        Route::Unanswerable
    }

    /// A `PaneCountdownEnd` from L1.
    pub(crate) fn pane_countdown_end_frame(&mut self, payload: &[u8]) -> Route {
        let Ok((sid, end)) = marspot::shell_proto::decode_pane_countdown_end(payload) else {
            lx_warn!("core.pane_countdown_end.malformed", "a PaneCountdownEnd frame that does not read", len = payload.len());
            return Route::Unanswerable;
        };
        if self.notices.countdown.forget(sid) {
            lx_event!("PANE_COUNTDOWN_END", "the countdown over the pane came down", session = sid, end = end as u32);
            self.countdown_render_all();
        }
        Route::Unanswerable
    }

    /// The person stays: the shell is told, and the card comes down.
    fn countdown_cancel(&mut self, sid: u64, by: CancelBy) {
        self.notices.countdown.forget(sid);
        self.pending_to_shell.push((MsgType::CountdownCancel, encode_countdown_cancel(sid, by)));
        lx_event!("PANE_COUNTDOWN_CANCELLED", "the person stayed on the account", session = sid, by = by as u32);
        self.countdown_render_all();
    }

    /// A key for the pane in use in window `wi`: whether it was the `c`
    /// that cancels the count over it.  Any other key starts it over.
    pub(crate) fn countdown_takes_key(&mut self, wi: usize, event: &MarspotKeyEvent, mods: Modifiers) -> bool {
        let Some(sid) = self.focused_session(wi).filter(|s| self.notices.countdown.has(*s)) else { return false };
        if event.state != KeyState::Pressed {
            return false;
        }
        let plain = !(mods.control || mods.alt || mods.super_ || mods.shift);
        if plain && event.logical == LogicalKey::Char('c') && win!(self, wi).ime_preedit.is_empty() {
            self.pane_control.shadows.peeks.held.swallowed(&event.logical);
            self.countdown_cancel(sid, CancelBy::Key);
            return true;
        }
        self.notices.countdown.typed(sid, now_ms());
        false
    }

    /// A press at `(x, y)` in window `wi`: on a countdown's card it
    /// cancels that count and is taken.
    pub(crate) fn countdown_press(&mut self, wi: usize, x: f64, y: f64) -> bool {
        if self.notices.countdown.0.is_empty() || self.windows.get(wi).is_none() {
            return false;
        }
        for idx in 0..win!(self, wi).panes.len() {
            let Some(sid) = self.shown_pane(wi, idx).and_then(Pane::shelld_session_id) else { continue };
            if self.countdown_card_at(wi, idx, sid).is_some_and(|r| r.contains(x, y)) {
                self.countdown_cancel(sid, CancelBy::Click);
                return true;
            }
        }
        false
    }

    /// Where the countdown card over `sid`, shown in slot `idx` of
    /// window `wi`, stands; none while a lock's card is drawn there.
    pub(crate) fn countdown_card_at(&mut self, wi: usize, idx: usize, sid: u64) -> Option<marspot_term::layout::Rect> {
        if self.busy_locks(sid) || !self.notices.countdown.has(sid) {
            return None;
        }
        let (cw, ch) = self.renderer.cell_dims();
        let l = &win!(self, wi).layout;
        let cell = l.cells.get(idx)?;
        let inner = ((cell.x + l.padding) as f32, (cell.y_top + l.cell_title_h + l.padding) as f32);
        let grid = self.shown(wi, idx).session().grid();
        let dims = (grid.cols(), grid.rows());
        let text = self.notices.countdown.card(sid, now_ms())?;
        marspot::ui::components::pane_busy::layout(text, inner, dims, (cw as f32, ch as f32)).map(|l| l.card)
    }

    /// Before window `wi` is drawn: the cards over its first `cells`
    /// slots made again where their second turned.
    pub(crate) fn countdown_cards_refresh(&mut self, wi: usize, cells: usize) {
        if self.notices.countdown.0.is_empty() {
            return;
        }
        let wall = now_ms();
        for i in 0..cells {
            let Some(sid) = self.shown_pane(wi, i).and_then(Pane::shelld_session_id) else { continue };
            self.notices.countdown.card(sid, wall);
        }
    }



    /// Once per loop turn: a card past its grace comes down, and a shown
    /// one whose second turned is drawn again.
    pub(crate) fn countdown_tick(&mut self) {
        if self.notices.countdown.0.is_empty() {
            return;
        }
        let wall = now_ms();
        for sid in self.notices.countdown.expire(wall) {
            lx_warn!("core.pane_countdown.unended", "a countdown the shell never ended came down by itself", session = sid);
            self.countdown_render_all();
        }
        if self.notices.countdown.turned(wall, |sid| self.on_visible_screen(sid)) {
            self.countdown_render_all();
        }
    }

    /// How long the loop may sleep before a countdown needs looking at.
    pub(crate) fn countdown_wait(&self) -> Option<Duration> {
        self.notices.countdown.wait(now_ms(), |sid| self.on_visible_screen(sid))
    }
}

#[cfg(test)]
#[path = "pane_countdown_tests.rs"]
mod tests;
