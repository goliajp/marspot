//! How much of the quota lapsing at renewals demand could have used:
//! the largest flow from short demand to lapses, each unit of demand
//! short at a moment going to at most one lapse whose account could
//! have served it then, each lapse taking no more than it lapsed.
//!
//! Demand comes in classes (restricted, plain), short by step; a lapse
//! says from which step to which it could take each class.  Steps whose
//! set of takers is the same are summed into one node first, so the
//! graph has a few dozen nodes whatever the run's length.

/// One lapse: what lapsed, and per class the steps `[from, to)` in
/// which its account could have served that class.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Lapse {
    pub amount: f64,
    pub span: [(usize, usize); 2],
}

const EPS: f64 = 1e-12;

/// The largest amount of `short` (per step, per class) the lapses can
/// take.
pub(super) fn matched(short: &[[f64; 2]], lapses: &[Lapse]) -> f64 {
    let lapses: Vec<&Lapse> = lapses.iter().filter(|l| l.amount > EPS).collect();
    if lapses.is_empty() {
        return 0.0;
    }
    let mut cuts: Vec<usize> = vec![0, short.len()];
    for l in &lapses {
        for (a, b) in l.span {
            cuts.extend([a.min(short.len()), b.min(short.len())]);
        }
    }
    cuts.sort_unstable();
    cuts.dedup();
    // nodes: source, one per segment and class, one per lapse, sink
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
                if l.span[c].0 <= a && b <= l.span[c].1 {
                    g.add(node, first_lapse + j, f64::INFINITY);
                }
            }
        }
    }
    for (j, l) in lapses.iter().enumerate() {
        g.add(first_lapse + j, sink, l.amount);
    }
    g.max(src, sink)
}

/// A dense residual graph; the graphs here have under two hundred nodes.
struct Flow {
    n: usize,
    cap: Vec<f64>,
}

impl Flow {
    fn new(n: usize) -> Flow {
        Flow { n, cap: vec![0.0; n * n] }
    }

    fn add(&mut self, a: usize, b: usize, c: f64) {
        self.cap[a * self.n + b] += c;
    }

    /// Shortest augmenting paths until none is left.
    fn max(&mut self, s: usize, t: usize) -> f64 {
        let n = self.n;
        let mut total = 0.0;
        loop {
            let mut prev = vec![usize::MAX; n];
            prev[s] = s;
            let mut queue = std::collections::VecDeque::from([s]);
            while let Some(u) = queue.pop_front() {
                for v in 0..n {
                    if prev[v] == usize::MAX && self.cap[u * n + v] > EPS {
                        prev[v] = u;
                        queue.push_back(v);
                    }
                }
            }
            if prev[t] == usize::MAX {
                return total;
            }
            let mut push = f64::INFINITY;
            let mut v = t;
            while v != s {
                push = push.min(self.cap[prev[v] * n + v]);
                v = prev[v];
            }
            let mut v = t;
            while v != s {
                let u = prev[v];
                self.cap[u * n + v] -= push;
                self.cap[v * n + u] += push;
                v = u;
            }
            total += push;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lapse(amount: f64, a: (usize, usize), b: (usize, usize)) -> Lapse {
        Lapse { amount, span: [a, b] }
    }

    #[test]
    fn a_lapse_takes_only_the_short_demand_inside_its_span() {
        let short = vec![[0.0, 1.0]; 10];
        assert!((matched(&short, &[lapse(100.0, (0, 0), (2, 5))]) - 3.0).abs() < 1e-12);
        assert!((matched(&short, &[lapse(2.5, (0, 0), (0, 10))]) - 2.5).abs() < 1e-12);
        assert_eq!(matched(&short, &[lapse(5.0, (0, 10), (0, 0))]), 0.0, "plain demand is no restricted lapse's");
    }

    #[test]
    fn one_unit_of_short_demand_is_taken_once() {
        let short = vec![[0.0, 1.0]; 4];
        let two = [lapse(3.0, (0, 0), (0, 4)), lapse(3.0, (0, 0), (0, 4))];
        assert!((matched(&short, &two) - 4.0).abs() < 1e-12, "two lapses share the four units");
    }

    #[test]
    fn the_flow_routes_around_a_greedy_choice() {
        // steps 0-1 fit both lapses, steps 2-3 only the second: the first
        // must take the early units for both to fill
        let short = vec![[1.0, 0.0]; 4];
        let l = [lapse(2.0, (0, 2), (0, 0)), lapse(2.0, (0, 4), (0, 0))];
        assert!((matched(&short, &l) - 4.0).abs() < 1e-12);
        let mixed = vec![[1.0, 1.0]; 2];
        let l = [lapse(2.0, (0, 2), (0, 2)), lapse(2.0, (0, 0), (0, 2))];
        assert!((matched(&mixed, &l) - 4.0).abs() < 1e-12, "the restricted units go to the lapse that takes them");
    }
}
