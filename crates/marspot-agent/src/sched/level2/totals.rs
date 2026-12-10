//! What a plan's schedules cost.

/// What a set of schedules costs, weeks and stall hours.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Totals {
    pub lapsed: f64,
    /// Week left at the end that the loads then do not use up before
    /// the account's renewal after the horizon.
    pub lapse_after: f64,
    /// Restricted window left at a renewal inside the horizon, no more
    /// than the week then left: it lapses unused.  Not in `money`.
    pub lapsed_window: f64,
    /// Plain use beyond each account's spare, before `pi`.
    pub reserve_taken: f64,
    pub rewrites: f64,
    pub lost_work: f64,
    /// Rewrites paid at refusals.
    pub refused: f64,
    /// What is left at the end, at level 1's prices.
    pub left_value: f64,
    pub unserved: f64,
    pub money: f64,
    pub eff: f64,
    pub refusals: u16,
    pub switches: u16,
    /// Refusals of a pane on an account its schedule moved it to, for
    /// the restricted window while the week still holds, when the
    /// window is priced (`FableGuard::Price`).
    pub target_refusals: u16,
}

impl Totals {
    /// Target refusals not paid for by refusals the plan averts against
    /// doing nothing, which refuses `idle_refusals` panes.  It depends on
    /// the plan alone once the idle plan is fixed, so ranking by it first
    /// keeps the order transitive.
    pub fn excess(&self, idle_refusals: u16) -> u16 {
        #[cfg(test)]
        if no_rank() {
            return 0;
        }
        self.target_refusals.saturating_sub(idle_refusals.saturating_sub(self.refusals))
    }
}

#[cfg(test)]
thread_local! {
    /// Diagnostic: the excess is 0 on this thread, so the search ranks by
    /// money as it did before target refusals were counted.  Unset, it
    /// reads `DIAG_NO_RANK` from the environment.
    pub(super) static NO_RANK: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
pub(super) fn no_rank() -> bool {
    NO_RANK.with(|o| {
        let v = o.get().unwrap_or_else(|| std::env::var_os("DIAG_NO_RANK").is_some());
        o.set(Some(v));
        v
    })
}
