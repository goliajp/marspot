//! Moves that use up the week an account with a five-hour window would
//! lapse at its renewal inside the horizon, as far as its windows carry.
//!
//! The sweep ranks proposals at linear prices, under which a point on an
//! account that lapses soon costs the same as one on an account that
//! renews in a week, and the polish tries only the dearest panes; on
//! their own they stop after a few such moves however much is left to
//! lapse.  Here each pane that stays, fastest first, is tried onto each
//! account that lapsed week in the last run and passes the pane's hard
//! filters (`Grid::target`), at its first allowed cut and at the cut
//! from which it uses the rest up just by the renewal, alone and with a
//! return to where it was at the renewal; one is kept only if
//! the simulated cost falls and the plan still fits the fleet's day and
//! the hour's notices.
//!
//! Only accounts with a five-hour window: such a stock loses for good
//! every hour its panes use less than the window refills, and no later
//! move wins the hour back, while an account without one can be used up
//! at any pace before its renewal and is left to the sweep's drain
//! proposals.  Run on accounts without a window as well, the closed loop
//! was charged 0.86 points of Fable window lapsing over twenty weeks
//! against today's rule's 0.47 (0.23 without): the money does not price
//! the Fable window a plain pane takes on an account that lapses.
//!
//! An account with a five-hour window takes, before its renewal, no more
//! than its windows carry at the panes' levels: past that the panes wait
//! on it, not work.  Every search step that puts a pane on such an
//! account holds to that (`overfills`).

use super::grid::Grid;
use super::propose::allowed;
use super::search::{Cost, Eval};
use super::sim::Window;
use super::{Input, Sched};
use crate::quota::{EPS, FIVE_H};

pub(super) fn fill(e: &mut Eval, cur: &mut [Sched], cost: &mut Cost) {
    let n = e.input().accounts.len();
    let mut order: Vec<usize> = (0..cur.len()).filter(|&p| e.grid().movable(e.input(), p)).collect();
    {
        let input = e.input();
        let speed = |p: usize| input.panes[p].speed[0] + input.panes[p].speed[1];
        marspot_sort::by(&mut order, |a, b| speed(*b).total_cmp(&speed(*a)).then(input.panes[*a].sid.cmp(&input.panes[*b].sid)));
    }
    e.cost(cur);
    let lapsing: Vec<usize> = (0..n).filter(|&k| e.input().accounts[k].q.five.is_some() && e.grid().renews[k].is_some() && e.sim.lapsed[k] > EPS).collect();
    for k in lapsing {
        let r = e.grid().renews[k].expect("lapsing accounts renew inside the horizon");
        for &p in &order {
            let (input, g) = (e.input(), e.grid());
            if cur[p] != Sched::STAY || !g.target(input, p, k) {
                continue;
            }
            let mut cuts = [Some(g.first[p]), g.drain_cut(input, p, k).map(|c| c.max(g.first[p]))];
            if cuts[0] == cuts[1] {
                cuts[1] = None;
            }
            let back = g.on[p].filter(|_| input.panes[p].switches_left >= 2 && input.limits.hops >= 2);
            let mut kept = false;
            for c in cuts.into_iter().flatten().filter(|&c| c < r) {
                let one = Sched::one(k, c);
                let mut two = one;
                let ret = back.filter(|_| g.cuts[r] >= g.cuts[c] + input.limits.dwell_h - 1e-9);
                if let Some(j) = ret {
                    two.push(j, r);
                }
                for s in [Some(one), ret.map(|_| two)].into_iter().flatten() {
                    if !allowed(e.input(), e.grid(), &e.ctx.deadline, p, &s) {
                        continue;
                    }
                    let (was, before) = (cur[p], *cost);
                    if e.try_pane(cur, cost, p, s) {
                        if e.fits(cur) {
                            kept = true;
                        } else {
                            (cur[p], *cost) = (was, before);
                        }
                    }
                }
            }
            if kept {
                // the last kept run is the plan's: what lapses there now
                e.cost(cur);
                if e.sim.lapsed[k] <= EPS {
                    break;
                }
            }
        }
    }
}

/// Pane `p` following `s[p]` joins, before its renewal inside the
/// horizon, an account with a five-hour window whose windows do not
/// carry the panes `s` puts there.
pub(super) fn overfills(input: &Input, g: &Grid, s: &[Sched], p: usize) -> bool {
    s[p].hops().iter().any(|h| {
        let k = h.to as usize;
        input.accounts[k].q.five.is_some() && g.renews[k].is_some_and(|r| (h.at as usize) < r) && !carries(input, g, s, k)
    })
}

/// The five-hour windows of account `k` carry, before its renewal, the
/// panes `scheds` put on it at their levels, each for the hours it is
/// there.  True for an account with no window or no renewal inside the
/// horizon.
pub(super) fn carries(input: &Input, g: &Grid, scheds: &[Sched], k: usize) -> bool {
    let (Some(w), Some(r)) = (input.accounts[k].q.five, g.renews[k]) else { return true };
    let end = g.cuts[r];
    // the run's own reading of the window, so both agree on its refills
    let win = Window::of(Some(w));
    let (mut from, mut to, mut cap) = (0.0, win.renews, win.left);
    while from < end {
        let to_end = to.min(end);
        let mut drawn = 0.0;
        for (p, s) in scheds.iter().enumerate() {
            let v = input.panes[p].speed[0] + input.panes[p].speed[1];
            let (mut on, mut since) = (g.on[p], 0.0_f64);
            for h in s.hops() {
                let at = g.cuts[h.at as usize];
                if on == Some(k) {
                    drawn += v * (at.min(to_end) - since.max(from)).max(0.0);
                }
                (on, since) = (Some(h.to as usize), at);
            }
            if on == Some(k) {
                drawn += v * (to_end - since.max(from)).max(0.0);
            }
        }
        if drawn > cap + 1e-9 {
            return false;
        }
        (from, to, cap) = (to, to + FIVE_H, win.full);
    }
    true
}
