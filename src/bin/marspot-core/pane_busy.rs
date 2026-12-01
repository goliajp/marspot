//! A pane marspot itself is driving: the shell says `PaneBusy` while a
//! sequence of its own owns the pane and `PaneFree` when it is over.
//!
//! The lock lives here because the keyboard, the pointer and pastes
//! reach the panes through here.  While a pane is locked every key,
//! input-method composition, paste, file drop, mouse report and wheel
//! meant for it is dropped, not queued: typing that waited would land
//! in whatever the sequence left half done.  What acts on the window
//! (switching panes, closing one, the panels) works as always.
//!
//! The shell owns the sequences, so it says when one starts and ends;
//! the core only trusts it until the bound the shell gave runs out
//! (`started_ms + bound_ms`, wall clock), so a shell that died mid-way
//! cannot leave a pane locked.  Nothing is written down: a new core
//! starts with no locks and is told again by the shell.
//!
//! Over the pane a card says what is happening.  Nothing ticks for it:
//! the loop's wait includes the end of the bound, and, while a locked
//! pane is on the screen, the next whole second of its elapsed time.
//! A failure leaves the card up saying what failed and that input is
//! back, until the next key for that pane.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use marspot::shell_proto::{BusyEnd, PaneBusy, PaneFree};
use marspot::ui::components::pane_busy::{card_text, CardState};

use super::*;
use crate::pane_control::Route;

struct Lock {
    busy: PaneBusy,
    /// The elapsed second last drawn.
    drawn: u64,
    /// Input dropped while it held, said when it ends.
    dropped: u32,
}

enum State {
    Locked(Lock),
    Failed(Option<PaneBusy>, PaneFree),
}

/// One entry per pane at most, and a pane's entry goes with the pane.
#[derive(Default)]
pub(crate) struct Busies(HashMap<u64, State>);

pub(crate) fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn until_ms(b: &PaneBusy) -> u64 {
    b.started_ms.saturating_add(b.bound_ms as u64)
}

impl Busies {
    /// Whether `sid` is locked at wall clock `now`.
    pub(crate) fn locks(&self, sid: u64, now: u64) -> bool {
        matches!(self.0.get(&sid), Some(State::Locked(l)) if now < until_ms(&l.busy))
    }

    pub(crate) fn forget(&mut self, sid: u64) {
        self.0.remove(&sid);
    }

    /// The card over `sid`, if it has one, for pane `pane` (name and code).
    pub(crate) fn card(&self, sid: u64, pane: &str, now: u64) -> Option<String> {
        let home = std::env::var("HOME").unwrap_or_default();
        let state = match self.0.get(&sid)? {
            State::Locked(l) => CardState::Busy(&l.busy),
            State::Failed(b, f) => CardState::Failed(b.as_ref(), f),
        };
        Some(card_text(&state, pane, &home, now))
    }

    fn busy(&mut self, sid: u64, busy: PaneBusy) -> bool {
        match self.0.get_mut(&sid) {
            Some(State::Locked(l)) if l.busy == busy => false,
            Some(State::Locked(l)) => {
                l.busy = busy;
                true
            }
            _ => {
                self.0.insert(sid, State::Locked(Lock { busy, drawn: u64::MAX, dropped: 0 }));
                true
            }
        }
    }

    /// The lock on `sid` ends; a failure leaves its card up.  The input
    /// dropped while it held, when it held.
    fn free(&mut self, sid: u64, free: PaneFree) -> Option<u32> {
        let was = self.0.remove(&sid);
        let (busy, dropped) = match was {
            Some(State::Locked(l)) => (Some(l.busy), Some(l.dropped)),
            Some(State::Failed(b, _)) => (b, None),
            None => (None, None),
        };
        if free.end != BusyEnd::Done {
            self.0.insert(sid, State::Failed(busy, free));
        }
        dropped
    }

    /// Locks whose bound ran out by `now`, taken off.
    fn expire(&mut self, now: u64) -> Vec<u64> {
        let over: Vec<u64> = self
            .0
            .iter()
            .filter_map(|(sid, s)| matches!(s, State::Locked(l) if now >= until_ms(&l.busy)).then_some(*sid))
            .collect();
        for sid in &over {
            let free = PaneFree { end: BusyEnd::OverBound, step: self.current(*sid), detail: String::new() };
            self.free(*sid, free);
        }
        over
    }

    fn current(&self, sid: u64) -> u8 {
        match self.0.get(&sid) {
            Some(State::Locked(l)) => l.busy.current,
            _ => 0,
        }
    }

    /// How long from `now` until something about a lock changes: its
    /// bound runs out, or, for one `shown`, its elapsed second turns.
    fn wait(&self, now: u64, shown: impl Fn(u64) -> bool) -> Option<Duration> {
        self.0
            .iter()
            .filter_map(|(sid, s)| match s {
                State::Locked(l) => {
                    let end = until_ms(&l.busy).saturating_sub(now);
                    let tick = 1000 - now.saturating_sub(l.busy.started_ms) % 1000;
                    Some(if shown(*sid) { end.min(tick) } else { end })
                }
                State::Failed(..) => None,
            })
            .min()
            .map(Duration::from_millis)
    }

    /// Shown locks whose elapsed second changed since they were drawn.
    fn turned(&mut self, now: u64, shown: impl Fn(u64) -> bool) -> bool {
        let mut any = false;
        for (sid, s) in &mut self.0 {
            if let State::Locked(l) = s {
                let sec = now.saturating_sub(l.busy.started_ms) / 1000;
                if sec != l.drawn && shown(*sid) {
                    l.drawn = sec;
                    any = true;
                }
            }
        }
        any
    }
}

impl CoreApp {
    fn busy_render_all(&mut self) {
        self.windows.iter_mut().for_each(|w| w.needs_render = true);
    }

    /// A frame of how L1 has a pane drawn, routed with pane control.
    pub(crate) fn pane_look_frame(&mut self, f: &Frame) -> Option<Route> {
        Some(match f.msg_type {
            MsgType::PaneKept => self.kept_marked(&f.payload),
            MsgType::PaneBusy => self.pane_busy_frame(&f.payload),
            MsgType::PaneFree => self.pane_free_frame(&f.payload),
            _ => return None,
        })
    }

    /// A `PaneBusy` from L1.
    pub(crate) fn pane_busy_frame(&mut self, payload: &[u8]) -> Route {
        let Ok((sid, busy)) = marspot::shell_proto::decode_pane_busy(payload) else {
            lx_warn!("core.pane_busy.malformed", "a PaneBusy frame that does not read", len = payload.len());
            return Route::Unanswerable;
        };
        let (verb, step, bound) = (busy.verb as u32, busy.current as u32, busy.bound_ms);
        if self.notices.busy.busy(sid, busy) {
            lx_event!("PANE_BUSY", "marspot drives the pane; its input is dropped", session = sid, verb = verb, step = step, bound_ms = bound);
            self.busy_render_all();
        }
        Route::Unanswerable
    }

    /// A `PaneFree` from L1.
    pub(crate) fn pane_free_frame(&mut self, payload: &[u8]) -> Route {
        let Ok((sid, free)) = marspot::shell_proto::decode_pane_free(payload) else {
            lx_warn!("core.pane_free.malformed", "a PaneFree frame that does not read", len = payload.len());
            return Route::Unanswerable;
        };
        let end = free.end as u32;
        if let Some(dropped) = self.notices.busy.free(sid, free) {
            lx_event!("PANE_FREE", "the pane takes input again", session = sid, end = end, dropped = dropped);
        }
        self.busy_render_all();
        Route::Unanswerable
    }

    /// Whether input for session `sid` is to be dropped; counted when it is.
    pub(crate) fn busy_drops(&mut self, sid: u64) -> bool {
        let now = now_ms();
        if !self.notices.busy.locks(sid, now) {
            return false;
        }
        if let Some(State::Locked(l)) = self.notices.busy.0.get_mut(&sid) {
            l.dropped = l.dropped.saturating_add(1);
        }
        true
    }

    /// A key for the pane in use in window `wi`: whether it was dropped
    /// because that pane is locked.  A press dropped here has its
    /// release dropped too.
    pub(crate) fn busy_takes_key(&mut self, wi: usize, event: &MarspotKeyEvent, pressed: bool) -> bool {
        if !self.busy_drops_focused(wi) {
            return false;
        }
        if pressed {
            self.pane_control.shadows.peeks.held.swallowed(&event.logical);
        }
        true
    }

    /// [`Self::busy_drops`] for what slot `idx` of window `wi` shows.
    pub(crate) fn busy_drops_slot(&mut self, wi: usize, idx: usize) -> bool {
        let sid = self.shown_pane(wi, idx).and_then(Pane::shelld_session_id);
        sid.is_some_and(|s| self.busy_drops(s))
    }

    /// [`Self::busy_drops`] for the pane in use in window `wi`.
    pub(crate) fn busy_drops_focused(&mut self, wi: usize) -> bool {
        self.focused_session(wi).is_some_and(|s| self.busy_drops(s))
    }

    /// Whether `sid` is locked, without counting anything.
    pub(crate) fn busy_locks(&self, sid: u64) -> bool {
        self.notices.busy.locks(sid, now_ms())
    }

    /// A key reached the pane in use in window `wi`: a failure's card over
    /// it has been seen and comes down.
    pub(crate) fn busy_failure_seen(&mut self, wi: usize) {
        let Some(sid) = self.focused_session(wi) else { return };
        if matches!(self.notices.busy.0.get(&sid), Some(State::Failed(..))) {
            self.notices.busy.forget(sid);
            win!(self, wi).needs_render = true;
        }
    }

    /// The card over the pane showing `sid`, called `pane` on screen.
    pub(crate) fn busy_card(&self, sid: Option<u64>, pane: &str) -> Option<String> {
        let sid = sid?;
        let code = marspot_term::pane_code::known(sid);
        let pane = match code {
            Some(c) if !pane.contains(&format!("#{c:04}")) => format!("{pane} #{c:04}"),
            _ => pane.to_string(),
        };
        self.notices.busy.card(sid, pane.trim(), now_ms())
    }

    /// Once per loop turn: a lock past its bound comes off, and a shown
    /// lock whose elapsed second turned is drawn again.
    pub(crate) fn busy_tick(&mut self) {
        let now = now_ms();
        for sid in self.notices.busy.expire(now) {
            lx_warn!("core.pane_busy.over_bound", "a lock ran past its bound and came off without the shell", session = sid);
            self.busy_render_all();
        }
        let mut busy = std::mem::take(&mut self.notices.busy);
        let turned = busy.turned(now, |sid| self.on_visible_screen(sid));
        self.notices.busy = busy;
        if turned {
            self.busy_render_all();
        }
    }

    /// How long the loop may sleep before a lock needs looking at.
    pub(crate) fn busy_wait(&self) -> Option<Duration> {
        self.notices.busy.wait(now_ms(), |sid| self.on_visible_screen(sid))
    }
}

#[cfg(test)]
#[path = "pane_busy_tests.rs"]
pub(crate) mod tests;
