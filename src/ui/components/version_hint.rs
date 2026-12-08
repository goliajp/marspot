//! The toolbar's word that a silent update just landed.
//!
//! For a few seconds after a core takes over from one that ran another
//! version, the version label reads `old -> new` and its brightness
//! breathes, gently; then it is the new version alone.  The old version
//! is what the replaced core said it was, handed over by the shell: it
//! is never worked out here.  Nothing handed over, or this core's own
//! version handed over, shows nothing.
//!
//! The breathing draws frames only while a window shows it.  Once the
//! last window has drawn the plain label again, nothing here asks for a
//! frame or a wake-up.

use std::f32::consts::TAU;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// How long a window shows the hint, from its first toolbar after the
/// handover.
pub const RUN: Duration = Duration::from_secs(3);
/// How long after the handover a window may still start the hint: the
/// windows a new core is handed at its start draw well within it, and a
/// window opened later shows the plain label.
pub const OPEN: Duration = Duration::from_secs(3);
/// One breath, dimmer and back; the hint is two of them.
const BREATH: Duration = Duration::from_millis(1500);
/// How far the text dims at the bottom of a breath, as a share of its
/// alpha.  Brightness only: the colour is the label's own.
const DEPTH: f32 = 0.3;
/// The steps a breath is drawn in.  The toolbar is painted again only
/// when the step changes.
pub const LEVELS: u8 = 24;
/// How often the loop wakes while a hint is shown.
pub const STEP: Duration = Duration::from_millis(33);

struct Handover {
    /// `old -> new`, made once
    text: String,
    cells: usize,
    opened: Instant,
    /// when the last window that started the hint stops showing it
    ends: Option<Instant>,
}

static HANDOVER: Mutex<Option<Handover>> = Mutex::new(None);

fn handover() -> MutexGuard<'static, Option<Handover>> {
    HANDOVER.lock().unwrap_or_else(|e| e.into_inner())
}

/// The core this one replaced ran `old`, as its version line read.
/// Whether the hint will be shown: not when `old` is this core's own.
pub fn hand_over(old: &str, now: Instant) -> bool {
    let new = super::toolbar_view::version_label();
    if old.is_empty() || old == new {
        return false;
    }
    let text = format!("{old} -> {new}");
    let cells = text.chars().count();
    *handover() = Some(Handover { text, cells, opened: now, ends: None });
    true
}

/// Forget the handover, shown or not.  It is one per process, so a
/// test that reads it starts from here.
pub fn clear() {
    *handover() = None;
}

/// Paint with the hint's text, while there is one.
pub fn with_text<R>(f: impl FnOnce(&str) -> R) -> Option<R> {
    handover().as_ref().map(|h| f(&h.text))
}

/// Once per loop turn: whether the windows owe a frame for the hint.
/// True while one shows it, and once more after the last one stopped,
/// which draws the plain label; after that the handover is gone.
pub fn tick(now: Instant) -> bool {
    let mut g = handover();
    let Some(ends) = g.as_ref().and_then(|h| h.ends) else { return false };
    if now >= ends {
        *g = None;
    }
    true
}

/// How long the loop may sleep before the hint needs a frame; `None`
/// when no window shows it.
pub fn wait(now: Instant) -> Option<Duration> {
    let ends = handover().as_ref()?.ends?;
    Some(STEP.min(ends.saturating_duration_since(now)))
}

/// The brightness step `t` into the hint: 0 at full brightness, at the
/// start and the end of each breath, `LEVELS` at the dimmest.
pub fn level_at(t: Duration) -> u8 {
    let phase = t.as_secs_f32() / BREATH.as_secs_f32() * TAU;
    ((1.0 - phase.cos()) * 0.5 * LEVELS as f32).round() as u8
}

/// The share of its alpha the text is drawn with at step `level`.
pub fn alpha(level: u8) -> f32 {
    1.0 - DEPTH * level.min(LEVELS) as f32 / LEVELS as f32
}

/// The clock the frames read, which a test may set.
pub fn now() -> Instant {
    #[cfg(test)]
    if let Some(at) = CLOCK.get() {
        return at;
    }
    Instant::now()
}

#[cfg(test)]
thread_local! {
    static CLOCK: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

/// Make [`now`] read `at` on this thread, however long the frames take
/// to draw; `None` gives it back to the real clock.
#[cfg(test)]
pub(crate) fn clock_at(at: Option<Instant>) {
    CLOCK.set(at);
}

/// One window's hint: when its toolbar first showed it.
#[derive(Clone, Copy, Debug, Default)]
pub struct WindowHint {
    started: Option<Instant>,
}

impl WindowHint {
    /// The hint in a frame of this window at `now`: its brightness step
    /// and its width in cells; `None` for the plain label.
    pub fn at(&mut self, now: Instant) -> Option<(u8, usize)> {
        let mut g = handover();
        let h = g.as_mut()?;
        let start = match self.started {
            Some(s) => s,
            None if now < h.opened + OPEN => {
                self.started = Some(now);
                let end = now + RUN;
                h.ends = Some(h.ends.map_or(end, |e| e.max(end)));
                now
            }
            None => return None,
        };
        let t = now.saturating_duration_since(start);
        (t < RUN).then(|| (level_at(t), h.cells))
    }
}

#[cfg(test)]
#[path = "version_hint_tests.rs"]
mod tests;
