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
}
