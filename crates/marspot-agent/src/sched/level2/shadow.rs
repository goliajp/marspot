//! What one point of each account's room is worth to the fleet: the
//! shadow prices of the fleet's room over the class horizon.
//!
//! Each account holds two resources between its renewals: room Fable
//! can use (`f`, the Fable window, refilled when the window or the week
//! renews) and the week (`r`, refilled when the week renews).  Fable work
//! takes a point of both, other work a point of the week only.  Demand
//! is the panes' level speeds per class, constant over the horizon, and
//! a point of it can be served only by room that exists when it comes
//! (the room of the epoch it falls in): the room that renews before
//! demand reaches it lapses.  The most demand that can be served is a
//! maximum flow (every Fable epoch lies inside one week epoch, since
//! the window refills at the week's renewal too):
//!
//! `source → demand(class, segment) → Fable epoch → week epoch → sink`,
//! other work going straight to the week epoch.
//!
//! The price of a resource is what the served demand loses when it holds
//! `DELTA` less, per point: the cost of using it, which is unique where
//! the dual is not.  Room that would lapse unused costs nothing to use;
//! room the fleet will use up costs one point a point.  A pane's use is
//! priced by the epoch it falls in.
//!
//! An account closed now (a five-hour window or a login problem in the
//! way) holds no room over the whole horizon: the reading cannot say
//! when it opens again, and room counted for it would make every other
//! account's room look cheaper than it is.  A stale reading still holds
//! its room: it is the best reading there is, and the callers keep stale
//! accounts out of a move's targets themselves.
//!
//! Units: weeks (`0.01` is a point), hours from now.

use super::Input;
use crate::sched::level1::H1;
use crate::quota::EPS;

/// The room taken away to read a price, weeks.
const DELTA: f64 = 1e-6;

/// One epoch of one resource of one account: cap, from, to (hours).
#[derive(Clone, Copy, Debug, PartialEq)]
struct Epoch {
    cap: f64,
    from: f64,
    to: f64,
}

/// What using one point costs on an account from `from` to `to`: Fable
/// work (its window and the week together), other work.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub from: f64,
    pub to: f64,
    pub fable: f64,
    pub plain: f64,
    /// Room the span starts with: Fable can use, the week, the week only
    /// other work can use.
    pub room: [f64; 3],
}

/// Per account, by input order, the spans of its prices over the
/// horizon, earliest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prices {
    pub spans: Vec<Vec<Span>>,
    /// Demand the fleet's room serves over the horizon, weeks.
    pub served: f64,
}

impl Prices {
    /// The price of `[Fable, other]` use on account `j` at `at` hours.
    #[inline]
    pub fn at(&self, j: usize, at: f64) -> [f64; 2] {
        let s = &self.spans[j];
        let i = s.iter().position(|x| at < x.to - 1e-9).unwrap_or(s.len().saturating_sub(1));
        s.get(i).map_or([0.0; 2], |x| [x.fable, x.plain])
    }
}

/// The account a newcomer of `restricted` class using `rate` weeks an
/// hour for `hours` is cheapest on now, among those `open` admits (by
/// input order) whose room holds it: by price; at a tie, Fable work
/// where Fable has the most room, other work where the most room Fable
/// cannot use is; then input order.
pub fn place(p: &Prices, open: impl Fn(usize) -> bool, restricted: bool, rate: f64, hours: f64) -> Option<usize> {
    let (holds, tie) = if restricted { (0, 0) } else { (1, 2) };
    let need = (rate * hours).max(EPS);
    (0..p.spans.len())
        .filter(|&j| open(j) && p.spans[j].first().is_some_and(|s| s.room[holds] >= need))
        .min_by(|&a, &b| {
            let (x, y) = (&p.spans[a][0], &p.spans[b][0]);
            let (px, py) = if restricted { (x.fable, y.fable) } else { (x.plain, y.plain) };
            px.total_cmp(&py).then(y.room[tie].total_cmp(&x.room[tie])).then(a.cmp(&b))
        })
}

/// The fleet's room as epochs, the demand per class, and the segments.
struct Fleet {
    week: Vec<Vec<Epoch>>,
    fable: Vec<Vec<(Epoch, usize)>>,
    cuts: Vec<f64>,
    demand: [f64; 2],
}

fn epochs(cuts: &[f64], caps: impl Fn(usize) -> f64) -> Vec<Epoch> {
    cuts.windows(2).enumerate().map(|(k, w)| Epoch { cap: caps(k).max(0.0), from: w[0], to: w[1] }).collect()
}

fn fleet(input: &Input) -> Fleet {
    let mut cuts = vec![0.0, H1];
    let mut week = Vec::new();
    let mut fable = Vec::new();
    for a in input.accounts {
        let q = &a.q;
        let renews = |t: f64| (t > EPS && t < H1).then_some(t);
        let w: Vec<f64> = [Some(0.0), renews(q.t), Some(H1)].into_iter().flatten().collect();
        let tf = if q.tf > 0.0 { q.tf } else { q.t };
        let mut fc: Vec<f64> = [Some(0.0), renews(tf), renews(q.t), Some(H1)].into_iter().flatten().collect();
        fc.sort_by(f64::total_cmp);
        fc.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
        let open = if q.open { 1.0 } else { 0.0 };
        let we = epochs(&w, |k| open * if k == 0 { q.r } else { 1.0 });
        let fe: Vec<(Epoch, usize)> = epochs(&fc, |k| open * if k == 0 { q.f } else { input.window_full })
            .into_iter()
            .map(|e| (e, we.iter().position(|x| e.from < x.to - 1e-9).unwrap_or(we.len() - 1)))
            .collect();
        cuts.extend(fc);
        week.push(we);
        fable.push(fe);
    }
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    let mut demand = input.young;
    for p in input.panes {
        if p.restricted {
            demand[0] += p.speed[0];
            demand[1] += p.speed[1];
        } else {
            demand[1] += p.speed[0] + p.speed[1];
        }
    }
    Fleet { week, fable, cuts, demand }
}

/// The most demand the room serves, weeks.
fn served(f: &Fleet) -> f64 {
    let segs = f.cuts.len() - 1;
    let nf: usize = f.fable.iter().map(Vec::len).sum();
    let nw: usize = f.week.iter().map(Vec::len).sum();
    // nodes: source, sink, 2 per segment, Fable epoch in/out, week epochs
    let (src, sink) = (0, 1);
    let dem = |c: usize, s: usize| 2 + 2 * s + c;
    let fin = 2 + 2 * segs;
    let win = fin + 2 * nf;
    let mut g = Flow::new(win + nw);
    let mut fbase = Vec::new();
    let mut wbase = Vec::new();
    let (mut kf, mut kw) = (0, 0);
    for (we, fe) in f.week.iter().zip(&f.fable) {
        wbase.push(kw);
        for e in we {
            g.edge(win + kw, sink, e.cap);
            kw += 1;
        }
        fbase.push(kf);
        for (e, w) in fe {
            g.edge(fin + 2 * kf, fin + 2 * kf + 1, e.cap);
            g.edge(fin + 2 * kf + 1, win + wbase[wbase.len() - 1] + w, f64::INFINITY);
            kf += 1;
        }
    }
    for s in 0..segs {
        let (a, b) = (f.cuts[s], f.cuts[s + 1]);
        let len = b - a;
        g.edge(src, dem(0, s), f.demand[0] * len);
        g.edge(src, dem(1, s), f.demand[1] * len);
        let mid = 0.5 * (a + b);
        for j in 0..f.week.len() {
            if let Some(e) = f.fable[j].iter().position(|(e, _)| e.from <= mid && mid < e.to) {
                g.edge(dem(0, s), fin + 2 * (fbase[j] + e), f64::INFINITY);
            }
            if let Some(e) = f.week[j].iter().position(|e| e.from <= mid && mid < e.to) {
                g.edge(dem(1, s), win + wbase[j] + e, f64::INFINITY);
            }
        }
    }
    g.max(src, sink)
}

/// The prices of the fleet's room for `input`.
pub fn prices(input: &Input) -> Prices {
    let mut f = fleet(input);
    let base = served(&f);
    let mut spans = Vec::with_capacity(f.week.len());
    for j in 0..f.week.len() {
        let mut out = Vec::new();
        for k in 0..f.fable[j].len() {
            let (e, w) = f.fable[j][k];
            let plain = loss(&mut f, base, j, w, None);
            let fable = loss(&mut f, base, j, w, Some(k));
            let wk = f.week[j][w].cap;
            let room = [e.cap.min(wk), wk, (wk - e.cap).max(0.0)];
            out.push(Span { from: e.from, to: e.to, fable, plain, room });
        }
        spans.push(out);
    }
    Prices { spans, served: base }
}

/// What the served demand loses per point when account `j`'s week epoch
/// `w` (and its Fable epoch `k`, if any) holds a little less: `DELTA`,
/// or half the room where there is less than that.  Room that is not
/// there cannot be taken away and reads free; the callers keep work off
/// room that is not there by the room itself.
fn loss(f: &mut Fleet, base: f64, j: usize, w: usize, k: Option<usize>) -> f64 {
    let wk = f.week[j][w].cap;
    let fk = k.map(|k| f.fable[j][k].0.cap);
    let d = DELTA.min(0.5 * fk.map_or(wk, |x| x.min(wk)));
    if d <= 0.0 {
        return 0.0;
    }
    f.week[j][w].cap = wk - d;
    if let (Some(k), Some(x)) = (k, fk) {
        f.fable[j][k].0.cap = x - d;
    }
    let less = served(f);
    f.week[j][w].cap = wk;
    if let (Some(k), Some(x)) = (k, fk) {
        f.fable[j][k].0.cap = x;
    }
    // the flow's float noise, so equal prices compare equal
    (((base - less) / d).clamp(0.0, 1.0) * 1e4).round() / 1e4
}

/// A maximum flow by shortest augmenting paths over float capacities.
struct Flow {
    head: Vec<Vec<usize>>,
    to: Vec<usize>,
    cap: Vec<f64>,
}

impl Flow {
    fn new(n: usize) -> Flow {
        Flow { head: vec![Vec::new(); n], to: Vec::new(), cap: Vec::new() }
    }

    fn edge(&mut self, a: usize, b: usize, c: f64) {
        if c <= 0.0 {
            return;
        }
        self.head[a].push(self.to.len());
        self.to.push(b);
        self.cap.push(c);
        self.head[b].push(self.to.len());
        self.to.push(a);
        self.cap.push(0.0);
    }

    fn max(&mut self, s: usize, t: usize) -> f64 {
        let n = self.head.len();
        let mut total = 0.0;
        let mut prev = vec![usize::MAX; n];
        let mut queue = Vec::with_capacity(n);
        loop {
            prev.iter_mut().for_each(|p| *p = usize::MAX);
            queue.clear();
            queue.push(s);
            let mut i = 0;
            while i < queue.len() && prev[t] == usize::MAX {
                let u = queue[i];
                i += 1;
                for &e in &self.head[u] {
                    let v = self.to[e];
                    if v != s && prev[v] == usize::MAX && self.cap[e] > 1e-15 {
                        prev[v] = e;
                        queue.push(v);
                    }
                }
            }
            if prev[t] == usize::MAX {
                return total;
            }
            let mut push = f64::INFINITY;
            let mut v = t;
            while v != s {
                let e = prev[v];
                push = push.min(self.cap[e]);
                v = self.to[e ^ 1];
            }
            let mut v = t;
            while v != s {
                let e = prev[v];
                self.cap[e] -= push;
                self.cap[e ^ 1] += push;
                v = self.to[e ^ 1];
            }
            total += push;
        }
    }
}

#[cfg(test)]
#[path = "shadow_tests.rs"]
mod tests;
