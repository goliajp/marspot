//! A helper's time budget: what it started with and what was added,
//! when it runs out, and when the helper is reminded to write its
//! handoff before that.  Both moments come from the facts alone and
//! are waited for on the worker's clock (`timers`), so no timer wakes
//! for a helper that has nothing due.

use super::table::Helper;

/// The most minutes a helper is given in all, its start and every
/// extension together.
pub(super) use marspot_peer::control::request::helper::MAX_BUDGET_MIN;

/// How long before the end of a budget of `total_min` minutes the
/// helper is reminded: a sixth of it, between 3 and 10 minutes.
pub(super) fn lead_ms(total_min: u32) -> u64 {
    u64::from((total_min / 6).clamp(3, 10)) * 60_000
}

impl Helper {
    /// The minutes it has in all.
    pub fn budget_min(&self) -> u32 {
        self.started.budget_min.saturating_add(self.extra_min)
    }

    /// When its budget runs out, once its task went in.
    pub fn deadline_ms(&self) -> Option<u64> {
        self.delivered_ms.map(|d| d + u64::from(self.budget_min()) * 60_000)
    }

    /// When it is reminded of the end, while that reminder is still to
    /// go: one a deadline, so an extension arms it again.
    pub fn reminder_ms(&self) -> Option<u64> {
        let end = self.deadline_ms()?;
        (self.reminded_for != Some(end)).then(|| end.saturating_sub(lead_ms(self.budget_min())))
    }
}
