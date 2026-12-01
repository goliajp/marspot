//! v5: one model for where panes go, newcomers and moves alike.
//!
//! Each account is a two-resource polytope in 7d points: Fable work `x`
//! and other work `y` fit while `x ≤ (100 − Fable%)/2` and
//! `x + y ≤ 100 − 7d%`, refilled at the renewals; time is split at every
//! renewal inside the pane horizon (`v5_run::H`).  A layout (every pane on
//! an account) is run under nine demand scenarios, each class at its
//! low, level or high band (weights `Q` per class, so one scenario is
//! high Fable with low other work): every pane is pinned to its account
//! until refused or until the account renews, then its demand is free
//! and served as well as the fleet's remaining room allows.
//!
//! `J = Σ_s w_s (unserved_s + Σ_{refused in s} exit(p))`, weeks: the
//! demand the layout leaves unserved, and each pane its account runs
//! out under at what leaving costs.  A run-out the reading foresees is
//! left at a rest before it comes (today's rule leaves an account that
//! will not last two hours), so it costs a switch as measured: the
//! rewrite, the notice's minute of the pane's work, the background work
//! the restart kills.  Only a pane whose account is out now pays a
//! refusal as measured: the rewrite, 67 seconds of the pane's work, an
//! attended pane's owner waiting as long, the background work it kills.
//! Charging a foreseen run-out as a refusal would make every move that
//! puts it off look worth the 7 seconds between the two, however far
//! ahead it is.
//!
//! A move of `p` to `b` is worth `J(before) − J(after) − switch(p)`, the
//! switch at its measured cost alone (`value::switch_measured`).  A
//! newcomer (a helper, a new pane) goes where it raises `J` least.  At
//! an equal `J` the room's prices decide: what a point of the room costs
//! the served demand, weighted over the scenarios (`prices`), the
//! cheaper first; then the room that renews first (it can serve only a
//! part of the demand later room can, so using it first is never worse);
//! then other work where most room only it can use is, Fable work where
//! least is; then input order.
//!
//! Helpers are passed as `extra`: counted where they are, never moved.
//! Nothing here acts: the callers decide whether a move is made.

use super::exec::NOTICE_S;
use super::objective::{LOW, Q, REFUSAL_STALL_S};
use super::v5_run::{self, Bands};
use super::value::switch_measured;
use super::{Input, MIN_GAIN, Pane};
use crate::quota::{Class, EPS};

/// The scenarios and their weights.
pub fn scenarios() -> impl Iterator<Item = (Bands, f64)> {
    let band = [LOW, 0, 1];
    (0..3).flat_map(move |i| (0..3).map(move |k| (Bands { fable: band[i], plain: band[k] }, Q[i] * Q[k])))
}

/// What one refusal of `p` costs as measured, weeks.
pub fn refusal(p: &Pane) -> f64 {
    let att = if p.attended { 2.0 } else { 1.0 };
    p.rewrite + REFUSAL_STALL_S / 3600.0 * att * (p.speed[0] + p.speed[1]) + p.lost_work
}

/// What leaving an account that runs out `at` hours from now costs `p`:
/// a switch at a rest before, or a refusal when it is out now.
pub fn exit(p: &Pane, at: f64) -> f64 {
    if at <= EPS { refusal(p) } else { p.rewrite + (p.speed[0] + p.speed[1]) * NOTICE_S as f64 / 3600.0 + p.lost_work }
}

/// The objective of one layout, weeks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct J5 {
    pub unserved: f64,
    pub refused: f64,
    pub total: f64,
}

/// `J` with pane `i` of `input` on `on[i]` and `extra` where they are.
pub fn j(input: &Input, on: &[u8], extra: &[Pane]) -> J5 {
    let all: Vec<&Pane> = input.panes.iter().chain(extra).collect();
    let mut out = J5::default();
    for (b, w) in scenarios() {
        let panes: Vec<(u8, [f64; 2])> = all.iter().enumerate().map(|(i, p)| (on.get(i).copied().unwrap_or(p.on), v5_run::rates(p, b))).collect();
        let o = v5_run::run(input.accounts, input.window_full, &panes, input.young);
        out.unserved += w * (o.demand - o.served).max(0.0);
        out.refused += w * o.refused.iter().map(|(i, at)| exit(all[*i], *at)).sum::<f64>();
    }
    out.total = out.unserved + out.refused;
    out
}

/// Where each pane is now.
pub fn layout(input: &Input) -> Vec<u8> {
    input.panes.iter().map(|p| p.on).collect()
}

/// The accounts (by input order) a pane of `restricted` class may be
/// put on: open, freshly read, with room for its class.
pub fn takes(input: &Input, j: usize, restricted: bool) -> bool {
    let q = &input.accounts[j].q;
    let class = if restricted { Class::Restricted } else { Class::Plain };
    !q.stale && q.accepts(class) && (!restricted || q.phi() > EPS)
}

/// One pane's best move and what chose it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Move {
    pub sid: u64,
    pub from: u8,
    pub to: u8,
    pub before: J5,
    pub after: J5,
    pub switch: f64,
    pub value: f64,
}

impl Move {
    /// Worth making: it gains more than a plan must to differ from doing
    /// nothing (`MIN_GAIN`, five hundredths of a point).  Below that a
    /// move trades one later switch for one now, its gain inside the
    /// error of the speeds it was read from.
    pub fn worth(&self) -> bool {
        self.value > MIN_GAIN
    }

    pub fn line(&self) -> String {
        let t = |j: &J5| format!("unserved={:.5} refused={:.5} total={:.5}", j.unserved, j.refused, j.total);
        format!("sid={} P{} → P{} value={:.5} switch={:.5} before[{}] after[{}]", self.sid, self.from, self.to, self.value, self.switch, t(&self.before), t(&self.after))
    }
}

/// Each pane `movable` admits (by input order), valued against every
/// account that takes it and has not refused it: its best move, best
/// first; values at or below zero are kept.
pub fn moves(input: &Input, extra: &[Pane], movable: impl Fn(usize) -> bool) -> Vec<Move> {
    let on = layout(input);
    let before = j(input, &on, extra);
    let mut out: Vec<Move> = (0..input.panes.len())
        .filter(|i| movable(*i))
        .filter_map(|i| {
            let p = &input.panes[i];
            let switch = switch_measured(input, i);
            (0..input.accounts.len())
                .filter(|&k| {
                    let id = input.accounts[k].q.id;
                    id != p.on && p.barred & (1u64 << (id % 64)) == 0 && takes(input, k, p.restricted)
                })
                .map(|k| {
                    let mut to = on.clone();
                    to[i] = input.accounts[k].q.id;
                    let after = j(input, &to, extra);
                    Move { sid: p.sid, from: p.on, to: to[i], before, after, switch, value: before.total - after.total - switch }
                })
                .max_by(|a, b| a.value.total_cmp(&b.value).then(b.to.cmp(&a.to)))
        })
        .collect();
    marspot_sort::by(&mut out, |a, b| b.value.total_cmp(&a.value).then(a.sid.cmp(&b.sid)));
    out
}

#[path = "v5_place.rs"]
mod place_;
pub use place_::{Placed, place, prices};

#[cfg(test)]
#[path = "v5_tests.rs"]
mod tests;
