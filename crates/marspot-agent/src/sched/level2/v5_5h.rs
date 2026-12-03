//! The five-hour window in the v5 model: a third limit per account, a
//! rate limit rather than a stock.
//!
//! An account the feed reads a five-hour window for holds, besides its
//! week and its Fable window, what is left of the running window until
//! it renews, then a full window every five hours after.  Fable work and
//! other work draw on it alike, a point of either a point of it: the
//! readings so far cannot tell the models' weights apart.  An account
//! read with no such window has none, and the model runs on it exactly
//! as without this module.
//!
//! A pinned pane whose account's window is spent is not refused: it
//! waits for the renewal and goes on there, its demand meanwhile
//! unserved.  So staying costs the work not done while it waits and
//! leaving costs a switch, and a move is worth what `J` says.
//!
//! In the flow that serves freed demand, other work at a moment passes
//! the window running then; Fable work passes the Fable window first
//! and then any of the account's five-hour windows inside that Fable
//! window, so Fable work may be counted against a window other than the
//! one running when it comes.  The exact problem is not a flow (the two
//! windows cross, and only Fable work is bound by one of them); this
//! bounds each window and each class's total correctly.

use super::super::exec::NOTICE_S;
use super::super::flow::Flow;
use super::{Epoch, H, Room, cuts};
use crate::quota::EPS;

/// A window's length, hours.
pub const FIVE_H: f64 = 5.0;

/// A full five-hour window, weeks.  Measured on the one account with a
/// window, over its two whole windows in the samples: 31 points of the
/// window took 9 points of the week (each reading a whole point, so
/// within about a quarter).
pub const FIVE_FULL: f64 = 0.29;

/// One account's five-hour window as read.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Five {
    pub id: u8,
    /// Left of the running window, weeks.
    pub left: f64,
    /// Hours until it renews; at or below zero it has renewed and a
    /// full one runs from now.
    pub renews_h: f64,
    /// A full window, weeks.
    pub full: f64,
    /// The account is closed by this window alone: its room comes back
    /// at the renewal.
    pub only: bool,
}

/// At most this many accounts' windows: one for every id an account can
/// have, so no account's window is left out.
const CAP: usize = 1 << u8::BITS;

/// The accounts' five-hour windows, by id; an account not listed has
/// none.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fives {
    n: usize,
    at: [Five; CAP],
    /// Windows read past `CAP`, not planned: the caller says so.
    dropped: usize,
}

const ZERO: Five = Five { id: 0, left: 0.0, renews_h: 0.0, full: 0.0, only: false };

impl Fives {
    pub const NONE: Fives = Fives { n: 0, at: [ZERO; CAP], dropped: 0 };
    pub const CAP: usize = CAP;

    /// The first `CAP` of `list`; the rest are counted in `dropped`.
    pub fn of(list: &[Five]) -> Fives {
        let mut out = Fives::NONE;
        for f in list.iter().take(CAP) {
            out.at[out.n] = *f;
            out.n += 1;
        }
        out.dropped = list.len() - out.n;
        out
    }

    /// How many windows read were left out past `CAP`.
    pub fn dropped(&self) -> usize {
        self.dropped
    }

    pub fn get(&self, id: u8) -> Option<&Five> {
        self.at[..self.n].iter().find(|f| f.id == id)
    }

    pub fn is_empty(&self) -> bool {
        self.n == 0
    }
}

impl Default for Fives {
    fn default() -> Self {
        Fives::NONE
    }
}

/// The windows over the horizon: the running one until it renews, then
/// a full one every five hours.
pub(super) fn epochs(f: &Five) -> Vec<Epoch> {
    let mut out = Vec::new();
    let (mut from, mut to, mut cap) = (0.0, f.renews_h, f.left.max(0.0));
    if to <= EPS {
        (to, cap) = (FIVE_H, f.full);
    }
    while from < H - 1e-9 {
        out.push(Epoch { cap, from, to: to.min(H) });
        (from, to, cap) = (to, to + FIVE_H, f.full);
    }
    out
}

/// A pinned draw's way through the windows, one at a time.
pub(super) struct Gate {
    e: Vec<Epoch>,
    k: usize,
    c: f64,
}

impl Gate {
    pub(super) fn new(e: Vec<Epoch>) -> Gate {
        let c = e.first().map_or(f64::INFINITY, |x| x.cap);
        Gate { e, k: 0, c }
    }

    fn end(&self) -> f64 {
        self.e.get(self.k).map_or(f64::INFINITY, |x| x.to)
    }

    /// The step from `t` drawing `d` an hour: `free` as long as the week
    /// and the Fable window allow, cut at the window's end and at its
    /// room; a spent window waits to `fe` or its end.  Whether it draws.
    pub(super) fn step(&self, t: f64, fe: f64, d: f64, free: f64) -> (f64, bool) {
        if d > 0.0 && self.c <= EPS {
            return (fe.min(self.end()) - t, false);
        }
        let room = if d > 0.0 { self.c / d } else { f64::INFINITY };
        (free.min(self.end() - t).min(room), true)
    }

    /// `x` drawn, then the clock at `t`.
    pub(super) fn draw(&mut self, x: f64, t: f64) {
        self.c -= x;
        while self.k < self.e.len() && t >= self.e[self.k].to - 1e-12 {
            self.e[self.k].cap = self.c.max(0.0);
            self.k += 1;
            self.c = self.e.get(self.k).map_or(f64::INFINITY, |x| x.cap);
        }
    }

    /// The windows with what the draw left.
    pub(super) fn done(mut self) -> Vec<Epoch> {
        if let Some(x) = self.e.get_mut(self.k) {
            x.cap = self.c.max(0.0);
        }
        self.e
    }
}

/// The window of `e` running at `mid`.
pub(super) fn at(e: &[Epoch], mid: f64) -> Option<usize> {
    e.iter().position(|x| x.from <= mid && mid < x.to)
}

/// The windows of `e` that overlap `[from, to)`.
pub(super) fn over(e: &[Epoch], from: f64, to: f64) -> impl Iterator<Item = usize> + '_ {
    e.iter().enumerate().filter(move |(_, x)| x.from < to - 1e-9 && from < x.to - 1e-9).map(|(k, _)| k)
}

/// The most free demand the rooms serve: `pieces` are (from, rates) of
/// each freed pane, `young` demand free from the start.
pub(super) fn free(rooms: &[Room], pieces: &[(f64, [f64; 2])], young: [f64; 2]) -> f64 {
    let mut pts: Vec<Option<f64>> = vec![Some(0.0), Some(H)];
    for rm in rooms {
        pts.extend(rm.fable.iter().map(|(e, _)| Some(e.from)).chain(rm.five.iter().map(|e| Some(e.from))));
    }
    pts.extend(pieces.iter().map(|(at, _)| (*at < H).then_some(*at)));
    let c = cuts(&pts);
    let segs = c.len() - 1;
    let nf: usize = rooms.iter().map(|r| r.fable.len()).sum();
    let nw: usize = rooms.iter().map(|r| r.week.len()).sum();
    let n5: usize = rooms.iter().map(|r| r.five.len()).sum();
    let (src, sink) = (0, 1);
    let dem = |cl: usize, s: usize| 2 + 2 * s + cl;
    let fin = 2 + 2 * segs;
    let win = fin + 2 * nf;
    let vin = win + nw;
    let mut g = Flow::new(vin + 2 * n5);
    let (mut fbase, mut wbase, mut vbase) = (Vec::new(), Vec::new(), Vec::new());
    let (mut kf, mut kw, mut kv) = (0, 0, 0);
    for rm in rooms {
        wbase.push(kw);
        for e in &rm.week {
            g.edge(win + kw, sink, e.cap);
            kw += 1;
        }
        let w0 = wbase[wbase.len() - 1];
        vbase.push(kv);
        for e in &rm.five {
            let w = at(&rm.week, 0.5 * (e.from + e.to)).unwrap_or(rm.week.len() - 1);
            g.edge(vin + 2 * kv, vin + 2 * kv + 1, e.cap);
            g.edge(vin + 2 * kv + 1, win + w0 + w, f64::INFINITY);
            kv += 1;
        }
        let v0 = vbase[vbase.len() - 1];
        fbase.push(kf);
        for (e, w) in &rm.fable {
            g.edge(fin + 2 * kf, fin + 2 * kf + 1, e.cap);
            if rm.five.is_empty() {
                g.edge(fin + 2 * kf + 1, win + w0 + w, f64::INFINITY);
            }
            for v in over(&rm.five, e.from, e.to) {
                g.edge(fin + 2 * kf + 1, vin + 2 * (v0 + v), f64::INFINITY);
            }
            kf += 1;
        }
    }
    for s in 0..segs {
        let (a, b) = (c[s], c[s + 1]);
        let mut d = young;
        for (at, x) in pieces {
            if *at <= a + 1e-9 {
                d[0] += x[0];
                d[1] += x[1];
            }
        }
        g.edge(src, dem(0, s), d[0] * (b - a));
        g.edge(src, dem(1, s), d[1] * (b - a));
        let mid = 0.5 * (a + b);
        for (j, rm) in rooms.iter().enumerate() {
            if let Some(e) = rm.fable.iter().position(|(e, _)| e.from <= mid && mid < e.to) {
                g.edge(dem(0, s), fin + 2 * (fbase[j] + e), f64::INFINITY);
            }
            if let Some(v) = at(&rm.five, mid) {
                g.edge(dem(1, s), vin + 2 * (vbase[j] + v), f64::INFINITY);
            } else if rm.five.is_empty()
                && let Some(e) = rm.week.iter().position(|e| e.from <= mid && mid < e.to)
            {
                g.edge(dem(1, s), win + wbase[j] + e, f64::INFINITY);
            }
        }
    }
    g.max(src, sink)
}

/// Whether a pane refused by its account's five-hour window alone waits
/// for the renewal rather than moving: `J` for this one pane where the
/// fleet holds room for it, waiting leaves `rate` (weeks an hour) undone
/// for `wait_h`, moving costs `switch` (weeks: the rewrite, the notice's
/// minute of its work, the background work it kills).
pub fn waits(rate: f64, wait_h: f64, switch: f64) -> bool {
    rate.max(0.0) * wait_h.max(0.0) <= switch
}

/// A switch at a rest of a pane working at `rate`, weeks: what it
/// rewrites and the notice's minute of its work.
pub fn switch(rewrite: f64, rate: f64) -> f64 {
    rewrite + rate * NOTICE_S as f64 / 3600.0
}

#[cfg(test)]
#[path = "v5_5h_tests.rs"]
mod tests;
