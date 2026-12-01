//! What every run of the schedules reads besides the schedules.

use super::grid::Grid;
use super::sim::Sim;
use super::{H2, Input, Sched};
use crate::quota::EPS;

/// What every run reads besides the schedules.
pub(super) struct Ctx<'a, 'b> {
    pub input: &'a Input<'b>,
    pub grid: &'a Grid,
    /// Per account, when it empties at the high band if nobody moves,
    /// capped at the horizon: the deadline a switch off it is taken by.
    pub deadline: Vec<f64>,
    pub young_on: [Option<usize>; 2],
    /// Per account, it is open; it is open and fresh.
    pub open: Vec<bool>,
    pub fresh: Vec<bool>,
    /// The room's shadow prices use is charged at, if any.
    pub prices: Option<&'a super::shadow::Prices>,
}

impl<'a, 'b> Ctx<'a, 'b> {
    /// The context on `grid`, whose deadlines it takes.
    pub fn new(input: &'a Input<'b>, grid: &'a Grid) -> Self {
        let fresh = |j: &usize| input.accounts[*j].q.open && !input.accounts[*j].q.stale;
        let best = |room: &dyn Fn(usize) -> f64| (0..input.accounts.len()).filter(fresh).filter(|&j| room(j) > EPS).max_by(|&a, &b| room(a).total_cmp(&room(b)).then(b.cmp(&a)));
        let young_on = [best(&|j| input.accounts[j].q.phi()), best(&|j| input.accounts[j].q.r)];
        let open = input.accounts.iter().map(|a| a.q.open).collect();
        let fresh = input.accounts.iter().map(|a| a.q.open && !a.q.stale).collect();
        Ctx { input, grid, deadline: grid.deadline.clone(), young_on, open, fresh, prices: None }
    }

    /// When each account empties at the high band if nobody moves,
    /// capped at the horizon; and, for one that renews inside the horizon
    /// and lasts it, when it would empty past the horizon at the loads
    /// the horizon ends with.  Cut points do not change a run in which
    /// nobody moves, so any grid of the same input gives the same.
    pub fn deadlines(input: &'a Input<'b>, grid: &'a Grid) -> (Vec<f64>, Vec<Option<f64>>) {
        let c = Ctx::new(input, grid);
        let mut s = Sim::new(&c);
        let stay = vec![Sched::STAY; input.panes.len()];
        s.run(&c, &stay, 1);
        let capped = s.empty.iter().map(|e| e.unwrap_or(H2)).collect();
        let renews = |t: f64| t > 0.0 && t < H2;
        let beyond = (0..input.accounts.len()).map(|j| (s.empty[j].is_none() && (renews(input.accounts[j].q.t) || renews(input.accounts[j].q.tf))).then(|| s.lasts_after(&c, j)).flatten().map(|h| H2 + h)).collect();
        (capped, beyond)
    }
}
