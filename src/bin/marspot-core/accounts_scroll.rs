//! The wheel over the agent-accounts panel, and the frames its
//! scrollbar's fade is owed.
//!
//! The bar's look is a function of the clock (see `cc_usage_scroll`):
//! the loop wakes once, when the bar has stood for its hold, draws
//! while it fades, and then has nothing on a clock again.

use std::time::{Duration, Instant};

use super::*;

impl CoreApp {
    /// The wheel moved `dy_phys` pixels over window `wi` while the
    /// accounts panel is open.  The panel takes it whether or not its
    /// content can move.
    pub(crate) fn accounts_scroll(&mut self, wi: usize, dy_phys: f64) -> bool {
        let moved = win!(self, wi)
            .cc_usage_modal
            .as_ref()
            .is_some_and(|m| m.surface.borrow_mut().wheel(dy_phys, Instant::now()));
        win!(self, wi).needs_render |= moved;
        true
    }

    /// How long until some window's scrollbar starts to fade.
    pub(crate) fn accounts_bar_wait(&self, now: Instant) -> Option<Duration> {
        self.windows
            .iter()
            .filter_map(|w| w.cc_usage_modal.as_ref()?.surface.borrow().scroll.bar_wake(now))
            .min()
            .map(|at| at.saturating_duration_since(now))
    }

    /// Whether window `wi`'s scrollbar is fading at `now`, so another
    /// frame is owed.
    pub(crate) fn accounts_bar_fading(&self, wi: usize, now: Instant) -> bool {
        win!(self, wi).cc_usage_modal.as_ref().is_some_and(|m| m.surface.borrow().scroll.bar_fading(now))
    }

    /// Ask for a frame in every window whose scrollbar has begun to
    /// fade.
    pub(crate) fn accounts_bar_tick(&mut self, now: Instant) {
        for wi in 0..self.windows.len() {
            if self.accounts_bar_fading(wi, now) {
                win!(self, wi).needs_render = true;
            }
        }
    }
}

#[cfg(test)]
#[path = "accounts_scroll_tests.rs"]
mod tests;
