//! The five-hour window inside a run.
//!
//! An account the feed reads a five-hour window for serves no more than
//! what is left of the running window until it renews, then a full
//! window every five hours after; both classes draw on it alike.  A pane
//! on an account whose window is spent is not refused: it waits for the
//! renewal and goes on there, and what it would have used meanwhile is
//! demand not served.  An account read with no window runs as before.

use super::Sim;
use crate::quota::{EPS, FIVE_H, FiveHour};

/// One account's window during a run, weeks and hours from now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super) struct Window {
    pub left: f64,
    pub renews: f64,
    pub full: f64,
}

impl Window {
    /// No window: nothing ever bounds the account.
    pub const NONE: Window = Window { left: f64::INFINITY, renews: f64::INFINITY, full: f64::INFINITY };

    pub fn of(w: Option<FiveHour>) -> Window {
        match w {
            None => Window::NONE,
            Some(w) if w.renews_h <= EPS => Window { left: w.full, renews: FIVE_H, full: w.full },
            Some(w) => Window { left: w.left.max(0.0), renews: w.renews_h.min(FIVE_H), full: w.full },
        }
    }

    pub fn spent(&self) -> bool {
        self.left <= EPS
    }
}

impl Sim {
    /// Every window that renews by `at` is full again.
    pub(super) fn five_renew(&mut self, at: f64) {
        for w in &mut self.five {
            while w.renews <= at + 1e-12 {
                w.left = w.full;
                w.renews += FIVE_H;
            }
        }
    }

    /// `dt` cut where a window drawn on is spent or any window renews.
    pub(super) fn five_step(&self, at: f64, mut dt: f64) -> f64 {
        for (w, &[a, b]) in self.five.iter().zip(&self.load) {
            if !w.spent() && a + b > 0.0 && w.left / (a + b) < dt {
                dt = w.left / (a + b);
            }
            if w.renews > at && w.renews - at < dt {
                dt = w.renews - at;
            }
        }
        dt
    }
}
