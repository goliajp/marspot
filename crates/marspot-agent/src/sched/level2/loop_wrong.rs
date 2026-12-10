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

thread_local! {
    /// Per search: `[searches, the rank by target refusals changed the
    /// plan, the money-only plan's target refusals, of them the idle plan
    /// refuses the pane earlier, at the same hour or later, never; refusals of the ranked
    /// plan less the money plan's, its money less theirs (points), the
    /// ranked plan moves nobody]`.
    pub(super) static CONTRAST: RefCell<Vec<(i64, [f64; 9])>> = const { RefCell::new(Vec::new()) };
}

/// Each pane's first refusal after a hop of its schedule, and the first
/// refusal of each pane, when `s` runs at the level.
fn refusals_of(input: &Input, s: &[Sched]) -> (Vec<(usize, f64)>, Vec<Option<f64>>) {
    let g = Grid::new(input);
    let ctx = Ctx::new(input, &g);
    let mut sim = Sim::new(&ctx);
    sim.run(&ctx, s, 0);
    let mut first = vec![None; input.panes.len()];
    let mut target = Vec::new();
    for &(k, h) in &sim.refused {
        if first[k].is_none() {
            first[k] = Some(h);
        }
        let hop = s[k].hops().iter().map(|x| g.cuts[x.at as usize]).filter(|&t| t <= h).fold(None, |a: Option<f64>, t| Some(a.map_or(t, |a: f64| a.max(t))));
        let earlier = sim.refused.iter().any(|&(q, t)| q == k && t < h && hop.is_some_and(|x| t >= x));
        if hop.is_some() && !earlier {
            target.push((k, h));
        }
    }
    (target, first)
}

/// After a search at `now`: the plans with and without the rank by
/// target refusals, both from nobody moving.
pub(super) fn contrast(input: &Input, now: i64) {
    if !super::loop_diag::ON.get() {
        return;
    }
    // the two extra plans must not overwrite the claims the real search recorded
    super::loop_diag::ON.set(false);
    let was = super::totals::no_rank();
    let set = |v: bool| super::totals::NO_RANK.with(|o| o.set(Some(v)));
    set(false);
    let ranked = super::plan(input, None);
    set(true);
    let money = super::plan(input, None);
    set(was);
    super::loop_diag::ON.set(true);
    let mut r = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    if ranked.scheds != money.scheds {
        r[1] = 1.0;
        let idle = vec![Sched::STAY; input.panes.len()];
        let (_, idle_first) = refusals_of(input, &idle);
        let (target, _) = refusals_of(input, &money.scheds);
        for (k, h) in target {
            r[2] += 1.0;
            r[match idle_first[k] {
                Some(t) if t < h => 3,
                Some(_) => 4,
                None => 5,
            }] += 1.0;
        }
        r[6] = f64::from(ranked.totals.refusals) - f64::from(money.totals.refusals);
        r[7] = 100.0 * (ranked.totals.money - money.totals.money);
        r[8] = f64::from(u8::from(ranked.scheds.iter().all(|s| s.n == 0)));
    }
    CONTRAST.with(|v| v.borrow_mut().push((now, r)));
}

pub(super) fn reset() {
    CONTRAST.with(|v| v.borrow_mut().clear());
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
