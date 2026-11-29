//! The scenarios against solvers written apart from the planner: the
//! exhaustive max-flow of `oracle_tests` in every scenario, and, for
//! proposition 1, a min-cost flow over the two windows of each account
//! (a restricted unit passes the window, then the week; a plain unit the
//! week only) that first lets the least weighted lapse happen and then
//! serves the most weighted demand.  Where the least weighted unserved
//! demand and the least weighted lapse are one solution, both solvers
//! agree on both numbers.

use super::oracle_tests::optimum;
use super::tests::{KAPPA, Rng, random_accounts, world};
use super::*;

const TOL: f64 = 1e-9;

fn bands(rng: &mut Rng) -> Band {
    Band { lo: [0.2 + 0.6 * rng.next(), 0.4 + 0.5 * rng.next()], hi: [1.2 + 1.5 * rng.next(), 1.1 + 0.8 * rng.next()] }
}

/// Every scenario of 200 worlds without rate windows and 100 with one
/// serves what the exhaustive optimum serves at its demand.
#[test]
fn sched_level1_every_scenario_equals_the_exhaustive_fluid_optimum() {
    let mut rng = Rng(17);
    for w in 0..300 {
        let n = 1 + (rng.next() * 5.0) as usize;
        let accounts = random_accounts(&mut rng, n, 6.0);
        let mid = [rng.next() * 0.03, rng.next() * 0.06];
        let band = bands(&mut rng);
        let closures: Vec<Closure> = if w < 200 {
            Vec::new()
        } else {
            let a = (rng.next() * accounts.len() as f64) as usize;
            let from = rng.steps(6.0, 20) - 6.0;
            vec![Closure { account: accounts[a].id, from_h: from, to_h: from + rng.steps(6.0, 4) }]
        };
        let closed = |a: usize, at: f64| closures.iter().any(|c| c.account == accounts[a].id && c.from_h <= at && at < c.to_h);
        let x = World { closures: &closures, ..world(&accounts, mid, mid[0] * 2.0) };
        let all = scenarios(&x, band);
        for (k, s) in all.each.iter().enumerate() {
            let (r, p) = optimum(&accounts, s.demand, 6.0, &closed);
            assert!((s.served[0] - r).abs() < TOL && (s.served[1] - p).abs() < TOL, "world {w} scenario {k}: {:?} against {r} {p}", s.served);
            let asked = s.demand.map(|d| d * H1);
            assert!((s.served[0] + s.unserved[0] - asked[0]).abs() < TOL && (s.served[1] + s.unserved[1] - asked[1]).abs() < TOL, "world {w} scenario {k}");
        }
        let unserved_min: f64 = Q.iter().zip(&all.each).map(|(q, s)| q * s.weighted_unserved()).sum();
        assert!((all.unserved_min - unserved_min).abs() < TOL);
    }
}

/// A residual graph with costs.
struct Net {
    head: Vec<Vec<usize>>,
    to: Vec<usize>,
    cap: Vec<f64>,
    cost: Vec<f64>,
}

impl Net {
    fn new(n: usize) -> Net {
        Net { head: vec![Vec::new(); n], to: Vec::new(), cap: Vec::new(), cost: Vec::new() }
    }

    /// The edge's index, for reading its flow back.
    fn edge(&mut self, a: usize, b: usize, c: f64, cost: f64) -> usize {
        let e = self.to.len();
        for (x, y, c, cost) in [(a, b, c, cost), (b, a, 0.0, -cost)] {
            self.head[x].push(self.to.len());
            self.to.push(y);
            self.cap.push(c);
            self.cost.push(cost);
        }
        e
    }

    fn flow(&self, e: usize) -> f64 {
        self.cap[e ^ 1]
    }

    /// Successive cheapest paths from `s` to `t` while a path lowers the
    /// cost: the flow of least cost, whatever its size.
    fn cheapest(&mut self, s: usize, t: usize) {
        loop {
            let n = self.head.len();
            let (mut dist, mut via, mut queued) = (vec![f64::INFINITY; n], vec![usize::MAX; n], vec![false; n]);
            dist[s] = 0.0;
            let mut queue = std::collections::VecDeque::from([s]);
            while let Some(x) = queue.pop_front() {
                queued[x] = false;
                for &e in &self.head[x] {
                    let y = self.to[e];
                    if self.cap[e] > 1e-13 && dist[x] + self.cost[e] < dist[y] - 1e-12 {
                        (dist[y], via[y]) = (dist[x] + self.cost[e], e);
                        if !queued[y] {
                            queued[y] = true;
                            queue.push_back(y);
                        }
                    }
                }
            }
            if dist[t] >= -1e-12 {
                return;
            }
            let (mut d, mut y) = (f64::INFINITY, t);
            while y != s {
                d = d.min(self.cap[via[y]]);
                y = self.to[via[y] ^ 1];
            }
            let mut y = t;
            while y != s {
                self.cap[via[y]] -= d;
                self.cap[via[y] ^ 1] += d;
                y = self.to[via[y] ^ 1];
            }
        }
    }
}

/// `(weighted lapse, weighted unserved)` of the plan that lets the least
/// weighted lapse happen and, among those, leaves the least weighted
/// demand unserved; times on `step`-hour boundaries, windows renewing
/// with the week.  With `to_end`, what renewed supply holds at the
/// horizon's end lapses there too.
fn least_lapse_first(accounts: &[Quant], demand: [f64; 2], beta: f64, step: f64, to_end: bool) -> (f64, f64) {
    // a unit of lapse outweighs any served demand
    const M: f64 = 1000.0;
    let steps = (H1 / step) as usize;
    let (src, sink) = (0, 1);
    let job = |k: usize, s: usize| 2 + k * steps + s;
    // per account and side (before, after the renewal): window in/out, week in/out
    let node = |a: usize, side: usize, n: usize| 2 + 2 * steps + (a * 2 + side) * 4 + n;
    let mut net = Net::new(2 + 2 * steps + accounts.len() * 8);
    let (mut lapsing_w, mut lapsing_v) = (Vec::new(), Vec::new());
    for (a, x) in accounts.iter().enumerate() {
        for side in 0..2 {
            let (v, r) = if side == 0 { (x.f.max(0.0), x.r.max(0.0)) } else { (KAPPA, 1.0) };
            let ev = net.edge(node(a, side, 0), node(a, side, 1), v, 0.0);
            net.edge(node(a, side, 1), node(a, side, 2), f64::INFINITY, 0.0);
            let ew = net.edge(node(a, side, 2), node(a, side, 3), r, 0.0);
            net.edge(node(a, side, 3), sink, f64::INFINITY, 0.0);
            // the renewed side exists only for a renewal inside the horizon
            let lapsing = if side == 0 { x.t <= H1 || to_end } else { to_end && x.t < H1 };
            if lapsing {
                lapsing_v.push((ev, v));
                lapsing_w.push((ew, r));
            }
        }
        for s in 0..steps {
            let side = usize::from(s as f64 * step >= x.t);
            let lapses = (side == 0 && x.t <= H1) || to_end;
            for k in 0..2 {
                let worth = if k == 0 { 1.0 + beta } else { 1.0 };
                let cost = -worth * if lapses { M + 1.0 } else { 1.0 };
                net.edge(job(k, s), node(a, side, if k == 0 { 0 } else { 2 }), f64::INFINITY, cost);
            }
        }
    }
    let src_edges: Vec<Vec<usize>> = (0..2).map(|k| (0..steps).map(|s| net.edge(src, job(k, s), demand[k] * step, 0.0)).collect()).collect();
    net.cheapest(src, sink);
    let lapse_w: f64 = lapsing_w.iter().map(|&(e, r)| r - net.flow(e)).sum();
    let lapse_v: f64 = lapsing_v.iter().map(|&(e, v)| v - net.flow(e)).sum();
    let unserved = |k: usize| demand[k] * H1 - src_edges[k].iter().map(|&e| net.flow(e)).sum::<f64>();
    (lapse_w + beta * lapse_v, (1.0 + beta) * unserved(0) + unserved(1))
}

/// Proposition 1 on 200 worlds, each at a weight `β` of its own in
/// `(0, 2]`, with what is held at the horizon's end lapsing there: the
/// least-weighted-unserved plan of level 1 lets the least weighted lapse
/// happen, and the least-lapse-first plan leaves the least weighted
/// demand unserved.  Counting only the renewals, the least lapse can sit
/// below level 1's, never above, and only by serving less.
#[test]
fn sched_level1_least_unserved_and_least_lapse_are_one_solution() {
    let mut rng = Rng(19);
    let mut below = 0;
    for w in 0..200 {
        let n = 1 + (rng.next() * 5.0) as usize;
        let accounts = random_accounts(&mut rng, n, 6.0);
        let demand = [rng.next() * 0.03, rng.next() * 0.06];
        let beta = 2.0 * (1.0 - rng.next());
        let s = scenario(&world(&accounts, demand, 0.0), demand);
        let (lapse, unserved) = least_lapse_first(&accounts, demand, beta, 6.0, true);
        let l1_lapse = s.renewal_lapse[0] + s.held[0] + beta * (s.renewal_lapse[1] + s.held[1]);
        let l1_unserved = (1.0 + beta) * s.unserved[0] + s.unserved[1];
        assert!((l1_lapse - lapse).abs() < 1e-7, "world {w}: level 1 lets {l1_lapse} lapse to the end, the least is {lapse}");
        assert!((l1_unserved - unserved).abs() < 1e-7, "world {w}: level 1 leaves {l1_unserved} unserved, the least-lapse plan {unserved}");
        let (at_renewals, unserved_r) = least_lapse_first(&accounts, demand, beta, 6.0, false);
        let l1_at_renewals = s.renewal_lapse[0] + beta * s.renewal_lapse[1];
        assert!(at_renewals < l1_at_renewals + 1e-7, "world {w}: {at_renewals} above level 1's {l1_at_renewals}");
        if at_renewals < l1_at_renewals - 1e-7 {
            below += 1;
            assert!(unserved_r > l1_unserved + 1e-7, "world {w}: less lapse at the renewals without serving less");
        }
    }
    println!("worlds where the least lapse at the renewals alone serves less: {below} of 200");
}

/// With no restricted demand the window's lapse is the same whatever the
/// plan: the whole of every window renewing inside the horizon.
#[test]
fn sched_level1_with_no_restricted_demand_the_window_lapses_whole() {
    let mut rng = Rng(23);
    let accounts = random_accounts(&mut rng, 4, 6.0);
    for plain in [0.0, 0.01, 0.05, 0.2] {
        let s = scenario(&world(&accounts, [0.0, plain], 0.0), [0.0, plain]);
        let whole: f64 = accounts.iter().filter(|q| q.t <= H1).map(|q| q.f.max(0.0)).sum();
        assert!((s.renewal_lapse[1] - whole).abs() < TOL, "plain {plain}: {} against {whole}", s.renewal_lapse[1]);
    }
}

/// The weighted price is the scenarios' prices weighted by `Q`; a point
/// where restricted demand waits in every scenario is worth `1 + β`.
#[test]
fn sched_level1_scenario_prices_weigh_the_three() {
    // a tenth of a week before the renewal at 100 h against a point an hour asked
    let a = [tests::q(1, 0.1, 0.1, 100.0)];
    let s = scenarios(&world(&a, [0.01, 0.0], 0.01), Band::DEFAULT);
    for e in &s.each {
        assert!((e.price[0].unwrap()[0] - (1.0 + BETA)).abs() < 1e-6, "{:?}", e.price);
    }
    let want: f64 = Q.iter().zip(&s.each).map(|(q, e)| q * e.price[0].unwrap()[1]).sum();
    assert!((s.price[0].unwrap()[1] - want).abs() < TOL);
}

#[test]
fn sched_level1_the_line_carries_the_scenarios_in_points() {
    let a = [tests::q(3, 0.07, 0.07, 58.0), tests::q(7, 0.5, 0.0, 105.0)];
    let w = world(&a, [0.002, 0.03], 0.0339);
    let p = plan_in(&w, Band::DEFAULT);
    let l = p.scen.as_ref().unwrap().line(&[3, 7]);
    for part in ["scen=lo:u", ",mid:u", ",hi:u", ":l", " unserved_min=", " qprice=3:", ",7:"] {
        assert!(l.contains(part), "{part} missing: {l}");
    }
    assert_eq!(plan(&w).line(), p.line(), "the class line carries no scenario");
}

/// An account renewed by now gets a week from now to the horizon's end:
/// what it leaves of that week is held there, not lapsed, and the split
/// moves nothing between the two sums.
#[test]
fn sched_level1_a_week_renewed_by_now_is_held_not_lapsed() {
    for t in [-3.0, 0.0] {
        let a = [tests::q(1, 0.4, 0.2, t)];
        let s = scenario(&world(&a, [0.0, 0.001], 0.0), [0.0, 0.001]);
        let left = 1.0 - s.served[1];
        assert!(s.renewal_lapse[0].abs() < TOL, "t {t}: {:?}", s.renewal_lapse);
        assert!((s.held[0] - left).abs() < TOL, "t {t}: {:?} against {left}", s.held);
    }
}
