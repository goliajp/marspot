//! How much of the quota lapsing at renewals demand could have used:
//! the largest flow from short demand to lapses, each unit of demand
//! short at a moment going to at most one lapse whose account could
//! have served it then, each lapse taking no more than it lapsed.
//!
//! Demand comes in classes (restricted, plain), short by bin; a lapse
//! says from which bin to which it could take each class.  Bins whose
//! set of takers is the same are summed into one node, and the flow
//! runs on adjacency lists (Dinic), so forty weeks of eight accounts
//! stay a few thousand edges.

use std::collections::VecDeque;

/// One lapse: what lapsed, and per class the bins `[from, to)` in which
/// its account could have served that class.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lapse {
    pub amount: f64,
    pub span: [(usize, usize); 2],
}

const EPS: f64 = 1e-12;

/// The largest amount of `short` the lapses can take.
pub fn matched(short: &[[f64; 2]], lapses: &[Lapse]) -> f64 {
    matched_each(short, lapses).iter().sum()
}

/// What each lapse takes in a largest flow.
pub fn matched_each(short: &[[f64; 2]], lapses: &[Lapse]) -> Vec<f64> {
    let mut cuts: Vec<usize> = vec![0, short.len()];
    for l in lapses.iter().filter(|l| l.amount > EPS) {
        for (a, b) in l.span {
            cuts.extend([a.min(short.len()), b.min(short.len())]);
        }
    }
    cuts.sort_unstable();
    cuts.dedup();
    let segs = cuts.len() - 1;
    let (src, first_lapse) = (0, 1 + 2 * segs);
    let sink = first_lapse + lapses.len();
    let mut g = Flow::new(sink + 1);
    for s in 0..segs {
        let (a, b) = (cuts[s], cuts[s + 1]);
        for c in 0..2 {
            let amount: f64 = short[a..b].iter().map(|x| x[c].max(0.0)).sum();
            if amount <= EPS {
                continue;
            }
            let node = 1 + 2 * s + c;
            g.add(src, node, amount);
            for (j, l) in lapses.iter().enumerate() {
                if l.amount > EPS && l.span[c].0 <= a && b <= l.span[c].1 {
                    g.add(node, first_lapse + j, f64::INFINITY);
                }
            }
        }
    }
    let tail: Vec<usize> = lapses.iter().enumerate().map(|(j, l)| g.add(first_lapse + j, sink, l.amount.max(0.0))).collect();
    g.max(src, sink);
    tail.iter().zip(lapses).map(|(e, l)| (l.amount.max(0.0) - g.cap[*e]).max(0.0)).collect()
}

struct Flow {
    head: Vec<Vec<usize>>,
    to: Vec<usize>,
    cap: Vec<f64>,
}

impl Flow {
    fn new(n: usize) -> Flow {
        Flow { head: vec![Vec::new(); n], to: Vec::new(), cap: Vec::new() }
    }

    /// An edge `a → b` of capacity `c`; its index.
    fn add(&mut self, a: usize, b: usize, c: f64) -> usize {
        let e = self.to.len();
        self.head[a].push(e);
        self.to.push(b);
        self.cap.push(c);
        self.head[b].push(e + 1);
        self.to.push(a);
        self.cap.push(0.0);
        e
    }

    fn max(&mut self, s: usize, t: usize) -> f64 {
        let n = self.head.len();
        let mut total = 0.0;
        loop {
            let mut level = vec![usize::MAX; n];
            level[s] = 0;
            let mut q = VecDeque::from([s]);
            while let Some(u) = q.pop_front() {
                for &e in &self.head[u] {
                    let v = self.to[e];
                    if level[v] == usize::MAX && self.cap[e] > EPS {
                        level[v] = level[u] + 1;
                        q.push_back(v);
                    }
                }
            }
            if level[t] == usize::MAX {
                return total;
            }
            let mut it = vec![0usize; n];
            loop {
                let f = self.push(s, t, f64::INFINITY, &level, &mut it);
                if f <= EPS {
                    break;
                }
                total += f;
            }
        }
    }

    fn push(&mut self, u: usize, t: usize, limit: f64, level: &[usize], it: &mut [usize]) -> f64 {
        if u == t {
            return limit;
        }
        while it[u] < self.head[u].len() {
            let e = self.head[u][it[u]];
            let v = self.to[e];
            if self.cap[e] > EPS && level[v] == level[u] + 1 {
                let f = self.push(v, t, limit.min(self.cap[e]), level, it);
                if f > EPS {
                    self.cap[e] -= f;
                    self.cap[e ^ 1] += f;
                    return f;
                }
            }
            it[u] += 1;
        }
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lapse(amount: f64, a: (usize, usize), b: (usize, usize)) -> Lapse {
        Lapse { amount, span: [a, b] }
    }

    #[test]
    fn sched_sim_a_lapse_takes_only_the_short_demand_inside_its_span() {
        let short = vec![[0.0, 1.0]; 10];
        assert!((matched(&short, &[lapse(100.0, (0, 0), (2, 5))]) - 3.0).abs() < 1e-12);
        assert!((matched(&short, &[lapse(2.5, (0, 0), (0, 10))]) - 2.5).abs() < 1e-12);
        assert_eq!(matched(&short, &[lapse(5.0, (0, 10), (0, 0))]), 0.0, "plain demand is no restricted lapse's");
    }

    #[test]
    fn sched_sim_one_unit_of_short_demand_is_taken_once() {
        let short = vec![[0.0, 1.0]; 4];
        let two = [lapse(3.0, (0, 0), (0, 4)), lapse(3.0, (0, 0), (0, 4))];
        assert!((matched(&short, &two) - 4.0).abs() < 1e-12, "two lapses share the four units");
    }

    #[test]
    fn sched_sim_the_flow_routes_around_a_greedy_choice() {
        let short = vec![[1.0, 0.0]; 4];
        let l = [lapse(2.0, (0, 2), (0, 0)), lapse(2.0, (0, 4), (0, 0))];
        let each = matched_each(&short, &l);
        assert!((each[0] - 2.0).abs() < 1e-12 && (each[1] - 2.0).abs() < 1e-12);
        let mixed = vec![[1.0, 1.0]; 2];
        let l = [lapse(2.0, (0, 2), (0, 2)), lapse(2.0, (0, 0), (0, 2))];
        assert!((matched(&mixed, &l) - 4.0).abs() < 1e-12);
    }
}
