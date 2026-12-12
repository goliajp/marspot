//! When an account that turns a pane away takes it again, from the
//! account's own readings.

use super::{Class, EPS, FEED_STEP, KAPPA_FABLE, Quant};

impl Quant {
    /// The readings show this account has nothing left for a pane of
    /// `class`: its week, or a restricted pane's window, at a whole feed
    /// step or less.
    pub fn spent_for(&self, class: Class) -> bool {
        self.week_spent() || (class == Class::Restricted && self.window_spent())
    }

    fn week_spent(&self) -> bool {
        self.r <= FEED_STEP + EPS
    }

    fn window_spent(&self) -> bool {
        !self.window_unread && self.f <= KAPPA_FABLE * FEED_STEP + EPS
    }

    /// Hours until this account, turning a pane of `class` away, takes
    /// it again.  Where the week or a restricted pane's window reads
    /// spent, the latest renewal among those and a spent five-hour
    /// window.  Where no reading shows it spent, the refusal is taken as
    /// a short one: the five-hour window's renewal where one was read,
    /// else 0.  Only a reading showing the account spent makes it shut
    /// for days.
    pub fn back_in_h(&self, class: Class) -> f64 {
        let week = self.week_spent().then_some(self.t);
        let window = (class == Class::Restricted && self.window_spent()).then_some(self.tf);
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
