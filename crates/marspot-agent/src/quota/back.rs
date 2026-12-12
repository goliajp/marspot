//! Whether an account's readings leave it nothing for a pane, and when
//! an account that turns a pane away takes it again.

use super::{Class, EPS, FEED_STEP, Quant};

impl Quant {
    /// The latest reading leaves nothing at the bottom of the feed's
    /// step for a pane of `class`: its week, or for the restricted class
    /// its window, reads 99% or 100%.  `kappa` is what a full window
    /// holds, in weeks (`f` is read in those units; the week where
    /// unknown).  A window listed unread is no reading of it.
    pub fn at_last(&self, class: Class, kappa: Option<f64>) -> bool {
        self.week_at_last() || (class == Class::Restricted && self.window_at_last(kappa))
    }

    fn week_at_last(&self) -> bool {
        self.r <= FEED_STEP + EPS
    }

    fn window_at_last(&self, kappa: Option<f64>) -> bool {
        !self.window_unread && self.f <= kappa.unwrap_or(1.0) * FEED_STEP + EPS
    }

    /// Hours until this account, turning a pane of `class` away, takes
    /// it again (`kappa` as in `at_last`).  Where the week or a
    /// restricted pane's window reads at its last percent, the latest
    /// renewal among those and a spent five-hour window.  Where no
    /// reading shows it spent, the refusal is taken as a short one: the
    /// five-hour window's renewal where one was read, else 0.  Only a
    /// reading showing the account spent makes it shut for days.
    pub fn back_in_h(&self, class: Class, kappa: Option<f64>) -> f64 {
        let week = self.week_at_last().then_some(self.t);
        let window = (class == Class::Restricted && self.window_at_last(kappa)).then_some(self.tf);
        if week.is_none() && window.is_none() {
            return self.five.map_or(0.0, |w| w.renews_h.max(0.0));
        }
        let five = self.five.filter(|w| w.left <= EPS).map(|w| w.renews_h);
        [week, window, five].into_iter().flatten().fold(0.0, f64::max)
    }
}

#[cfg(test)]
#[path = "back_tests.rs"]
mod tests;
