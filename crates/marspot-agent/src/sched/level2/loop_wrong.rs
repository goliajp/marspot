//! Diagnostic records of the closed loop: at each search
//! the standing plan as each band runs it, the accounts as read and as
//! they were, and every pane's use step by step, so a refusal on a
//! switch's target can be set against what the plan expected there.

use std::cell::RefCell;

use super::ctx::Ctx;
use super::grid::Grid;
use super::sim::Sim;
use super::standing::Standing;
use super::{Input, Sched};
use crate::quota::Quant;

/// The standing plan after one search.
#[derive(Clone, Debug)]
pub(super) struct PlanRec {
    pub now: i64,
    /// Per pane: its account id now, then each switch as (hours, account id).
    pub path: Vec<(u8, Vec<(f64, u8)>)>,
    /// Refusals of the plan's runs at the level and the high band: pane, hours.
    pub refused: [Vec<(usize, f64)>; 2],
    /// Per pane: level and high-band speeds, `[restricted, plain]`.
    pub speed: Vec<[[f64; 2]; 2]>,
    /// Per account in id order: as read `[week, restricted window usable]`,
    /// as it was.
    pub read: Vec<[f64; 2]>,
    pub truth: Vec<[f64; 2]>,
    /// Per account in id order: hours to its week's renewal as read.
    pub renew: Vec<f64>,
}

/// One pane's use in one step: time, pane, account id, restricted, plain.
pub(super) type Use = (i64, usize, u8, f64, f64);

thread_local! {
    pub(super) static PLANS: RefCell<Vec<PlanRec>> = const { RefCell::new(Vec::new()) };
    pub(super) static USE: RefCell<Vec<Use>> = const { RefCell::new(Vec::new()) };
    /// Refusals with what ran out: time, pane, the restricted window (else the week).
    pub(super) static OUT: RefCell<Vec<(i64, usize, bool)>> = const { RefCell::new(Vec::new()) };
}

pub(super) fn reset() {
    PLANS.with(|v| v.borrow_mut().clear());
    USE.with(|v| v.borrow_mut().clear());
    OUT.with(|v| v.borrow_mut().clear());
}

pub(super) fn used(now: i64, k: usize, on: u8, a: f64, b: f64) {
    if super::loop_diag::ON.get() {
        USE.with(|v| v.borrow_mut().push((now, k, on, a, b)));
    }
}

pub(super) fn out(now: i64, k: usize, window: bool) {
    if super::loop_diag::ON.get() {
        OUT.with(|v| v.borrow_mut().push((now, k, window)));
    }
}

/// After a search at `now`: the standing plan on `input`, run at both bands.
pub(super) fn record(input: &Input, st: &Standing, now: i64, acc: &[(Quant, i64)]) {
    if !super::loop_diag::ON.get() {
        return;
    }
    let g = Grid::new(input);
    let scheds = st.schedules(input, &g, now).unwrap_or_else(|| vec![Sched::STAY; input.panes.len()]);
    let ctx = Ctx::new(input, &g);
    let mut sim = Sim::new(&ctx);
    let mut refused: [Vec<(usize, f64)>; 2] = Default::default();
    for (band, out) in refused.iter_mut().enumerate() {
        sim.run(&ctx, &scheds, band);
        *out = sim.refused.clone();
    }
    let path = input.panes.iter().zip(&scheds).map(|(p, s)| (p.on, s.hops().iter().map(|h| (g.cuts[h.at as usize], input.accounts[h.to as usize].q.id)).collect())).collect();
    let speed = input.panes.iter().map(|p| [p.speed, p.high]).collect();
    let read = input.accounts.iter().map(|a| [a.q.r, a.q.phi()]).collect();
    let truth = acc.iter().map(|(q, _)| [q.r, q.phi()]).collect();
    let renew = input.accounts.iter().map(|a| a.q.t).collect();
    PLANS.with(|v| v.borrow_mut().push(PlanRec { now, path, refused, speed, read, truth, renew }));
}
