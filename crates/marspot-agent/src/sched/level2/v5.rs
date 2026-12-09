//! v5: one model for where panes go, newcomers and moves alike.
//!
//! Each account is a two-resource polytope in 7d points: Fable work `x`
//! and other work `y` fit while `x ≤ (100 − Fable%)/2` and
//! `x + y ≤ 100 − 7d%`, refilled at the renewals; time is split at every
//! renewal inside the pane horizon (`v5_run::H`).  A layout (every pane on
//! an account) is run under nine demand scenarios, each class at its
//! low, level or high band (weights `Q` per class, so one scenario is
//! high Fable with low other work), the class's every pane and its young
//! demand together at the fleet's whole-day band (`Spread`): every pane is pinned to its account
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
use super::v5_run;
pub use super::v5_run::{Bands, FIVE_FULL, FIVE_H, Five, Fives, Spread, switch, waits};
use super::value::switch_measured;
use super::{Input, MIN_GAIN, Pane, TIE};
use crate::quota::{Class, EPS, FiveHour, spare_h};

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

/// One scenario of a layout: its bands and weight, the demand over the
/// horizon, what is served of it, how many panes are refused and what
/// leaving costs them, weeks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scenario {
    pub bands: Bands,
    pub w: f64,
    pub demand: f64,
    pub served: f64,
    pub refused: usize,
    pub exit: f64,
}

/// Each scenario of the layout with pane `i` of `input` on `on[i]` and
/// `extra` where they are.
pub fn each(input: &Input, sp: &Spread, on: &[u8], extra: &[Pane]) -> Vec<Scenario> {
    let all: Vec<&Pane> = input.panes.iter().chain(extra).collect();
    scenarios()
        .map(|(b, w)| {
            let m = sp.at(b);
            let panes: Vec<(u8, [f64; 2])> = all.iter().enumerate().map(|(i, p)| (on.get(i).copied().unwrap_or(p.on), v5_run::rates(p, m))).collect();
            let o = v5_run::run(input.accounts, input.window_full, &panes, [input.young[0] * m[0], input.young[1] * m[1]], sp.resets, &sp.fives);
            let exit = o.refused.iter().map(|(i, at)| exit(all[*i], *at)).sum::<f64>();
            Scenario { bands: b, w, demand: o.demand, served: o.served, refused: o.refused.len(), exit }
        })
        .collect()
}

/// Whether pane `i` of the layout `on` is not refused within the horizon
/// in the scenario that reads every class at its level.
pub fn holds(input: &Input, sp: &Spread, on: &[u8], extra: &[Pane], i: usize) -> bool {
    let m = sp.at(Bands { fable: 0, plain: 0 });
    let panes: Vec<(u8, [f64; 2])> = input.panes.iter().chain(extra).enumerate().map(|(k, p)| (on.get(k).copied().unwrap_or(p.on), v5_run::rates(p, m))).collect();
    let o = v5_run::run(input.accounts, input.window_full, &panes, [input.young[0] * m[0], input.young[1] * m[1]], sp.resets, &sp.fives);
    !o.refused.iter().any(|(k, _)| *k == i)
}

/// `J` with pane `i` of `input` on `on[i]` and `extra` where they are.
pub fn j(input: &Input, sp: &Spread, on: &[u8], extra: &[Pane]) -> J5 {
    let mut out = J5::default();
    for s in each(input, sp, on, extra) {
        out.unserved += s.w * (s.demand - s.served).max(0.0);
        out.refused += s.w * s.exit;
    }
    out.total = out.unserved + out.refused;
    out
}

/// Hours account `k` (by input order) has to spare before its room for
/// the class lapses in `lapse_h`, its five-hour window as `sp` reads it
/// bounding how fast that room can be used (`quota::spare_h`).
pub fn spare(input: &Input, sp: &Spread, k: usize, restricted: bool, lapse_h: f64) -> f64 {
    let q = &input.accounts[k].q;
    let five = sp.fives.get(q.id).map(|f| FiveHour { left: f.left, renews_h: f.renews_h, full: f.full });
    spare_h(lapse_h, if restricted { q.phi() } else { q.r }, five)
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
/// account that takes it, has not refused it, `keeps` it there (pane,
/// account id) and `holds` it at the level: its best move, best first;
/// values at or below zero are kept.  Targets whose values lie within
/// `TIE` of the best are equal: the one with the fewest hours to spare
/// before its week lapses is taken (`spare`: the one renewing first where
/// neither has a five-hour window), then the lower id.
///
/// A target that refuses the pane within the day is no place to work:
/// J frees its demand there to be served as well as the fleet's room
/// allows and prices the foreseen run-out as a switch at a rest, so a
/// move onto room about to run out read as a way into the best of the
/// fleet; simulated, such panes were refused hours after the move and
/// then went where the refusal sent them.
///
/// `keeps` is for the rule that runs beside: J counts a pane as staying
/// where it is put until it is refused or its account renews, so a
/// target the rule beside moves it off again is valued as a place it
/// stays and costs a second switch J never saw (simulated beside today's
/// rule: nearly half of the moves were followed within a day by one of
/// the rule's own, and the rule made as many moves as without them).
pub fn moves(input: &Input, sp: &Spread, extra: &[Pane], movable: impl Fn(usize) -> bool, keeps: impl Fn(usize, u8) -> bool) -> Vec<Move> {
    let on = layout(input);
    let before = j(input, sp, &on, extra);
    let mut out: Vec<Move> = (0..input.panes.len())
        .filter(|i| movable(*i))
        .filter_map(|i| {
            let p = &input.panes[i];
            let switch = switch_measured(input, i);
            let cands: Vec<(usize, Move)> = (0..input.accounts.len())
                .filter(|&k| {
                    let id = input.accounts[k].q.id;
                    id != p.on && !p.barred.has(id) && takes(input, k, p.restricted) && keeps(i, id)
                })
                .filter_map(|k| {
                    let mut to = on.clone();
                    to[i] = input.accounts[k].q.id;
                    if !holds(input, sp, &to, extra, i) {
                        return None;
                    }
                    let after = j(input, sp, &to, extra);
                    Some((k, Move { sid: p.sid, from: p.on, to: to[i], before, after, switch, value: before.total - after.total - switch }))
                })
                .collect();
            let best = cands.iter().map(|c| c.1.value).fold(f64::NEG_INFINITY, f64::max);
            let t = |k: usize| spare(input, sp, k, p.restricted, input.accounts[k].q.t);
            cands.into_iter().filter(|c| c.1.value >= best - TIE).min_by(|a, b| t(a.0).total_cmp(&t(b.0)).then(a.1.to.cmp(&b.1.to))).map(|c| c.1)
        })
        .collect();
    marspot_sort::by(&mut out, |a, b| b.value.total_cmp(&a.value).then(a.sid.cmp(&b.sid)));
    out
}

#[path = "v5_place.rs"]
mod place_;
pub use place_::{Placed, place, prices};

#[path = "v5_strand.rs"]
pub mod strand;

#[cfg(test)]
#[path = "v5_tests.rs"]
mod tests;
