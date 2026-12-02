//! One demand scenario of the v5 model over the pane horizon (`H`).
//!
//! Every account holds two resources in 7d points (weeks here): the week
//! and the Fable window, each refilled at its renewal; Fable work takes
//! a point of both, other work a point of the week.  A pane is pinned to
//! its account and drawn from it at its scenario rates until the account
//! refuses it (its class's room is spent: the window or the week for
//! Fable work, the week for other work) or the account's week renews.
//! From then on its demand is free: the most of all free demand the
//! fleet's remaining room can serve, room serving only demand that
//! comes before it renews, is a maximum flow
//!
//! `source → demand(class, segment) → Fable epoch → week epoch → sink`,
//!
//! other work going straight to the week epoch.  What a scenario serves
//! is what the pinned panes drew plus that flow.

use super::flow::Flow;
use super::{Account, Pane};
use crate::quota::EPS;
use crate::sched::forecast::{Forecast, band};
use crate::sched::level1::H2;

/// The horizon, hours: the pane horizon.  The panes' bands are what a
/// pane may use over about a day; held for the class horizon's week at
/// the high band, today's panes ask several times what the fleet holds,
/// every room reads scarce, and a move onto room renewing soon reads
/// worth points it never saves (simulated: eight to ten switches a day
/// against today's rule's two, with as little lapsing).
pub const H: f64 = H2;

/// The bands one scenario reads each class at: 0 the level, 1 the high
/// band, `objective::LOW` the low band.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bands {
    pub fable: usize,
    pub plain: usize,
}

/// How far each class's demand over the horizon strays from its level,
/// `[Fable work, other work]`, as multipliers of every pane's level and
/// the young demand together.  The fleet's whole-day band, not a pane's:
/// one pane's six hours stray far more than the fleet's day does, and
/// every pane at its own high band at once for a day asks of the fleet
/// what it never asks.
///
/// `resets` are the resets expected inside the horizon, `[full, window]`:
/// room the readings do not show yet.  Each brings an account back where
/// the fleet runs short, so the model counts it as room any freed demand
/// may use: a full reset a week and a window, a window reset a window
/// and `WINDOW_RESET_WEEK` of a week.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spread {
    pub lo: [f64; 2],
    pub hi: [f64; 2],
    pub resets: [f64; 2],
}

/// Of a week, what a window reset gives back.
pub const WINDOW_RESET_WEEK: f64 = 0.5;

impl Spread {
    /// The forecast's fleet day band of each class; without a forecast,
    /// the class's default band.
    pub fn of(f: Option<&Forecast>) -> Spread {
        let d = [band::DEFAULT_RESTRICTED, band::DEFAULT_PLAIN];
        let at = |c: usize| f.map_or(d[c], |f| (f.fleet[c].day_band.lo, f.fleet[c].day_band.hi));
        Spread { lo: [at(0).0, at(1).0], hi: [at(0).1, at(1).1], resets: [0.0; 2] }
    }

    /// With `per_day` resets a day expected, `[full, window]`.
    pub fn with_resets(self, per_day: [f64; 2]) -> Spread {
        Spread { resets: per_day.map(|r| r * H / 24.0), ..self }
    }

    /// The multipliers of scenario `b`, `[Fable work, other work]`.
    pub fn at(&self, b: Bands) -> [f64; 2] {
        let m = |band: usize, c: usize| match band {
            0 => 1.0,
            1 => self.hi[c],
            _ => self.lo[c],
        };
        [m(b.fable, 0), m(b.plain, 1)]
    }
}

/// A pane's demand under the multipliers `m`, `[Fable work, other work]`,
/// weeks an hour.  The Fable bits of a pane on another model are other
/// work: the other models take them when Fable is out.  The multipliers
/// are the fleet's next day against its last, so they scale the pane's
/// 24-hour mean, not its level: on a pane in a burst the level is the
/// burst already, and the high band on top of it asked of the fleet
/// what its next day never brought.
pub fn rates(p: &Pane, m: [f64; 2]) -> [f64; 2] {
    let x = p.mean;
    if p.restricted { [x[0] * m[0], x[1] * m[1]] } else { [0.0, (x[0] + x[1]) * m[1]] }
}

/// One epoch of one resource: cap, from, to (hours).
#[derive(Clone, Copy, Debug)]
struct Epoch {
    cap: f64,
    from: f64,
    to: f64,
}

/// An account's room over the horizon; each Fable epoch lies inside one
/// week epoch (the window refills at the week's renewal too).
#[derive(Clone, Debug)]
struct Room {
    week: Vec<Epoch>,
    fable: Vec<(Epoch, usize)>,
}

fn cuts(points: &[Option<f64>]) -> Vec<f64> {
    let mut c: Vec<f64> = points.iter().flatten().copied().collect();
    marspot_sort::by(&mut c, f64::total_cmp);
    c.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    c
}

fn epochs(c: &[f64], cap: impl Fn(usize) -> f64) -> Vec<Epoch> {
    c.windows(2).enumerate().map(|(k, w)| Epoch { cap: cap(k).max(0.0), from: w[0], to: w[1] }).collect()
}

/// An account closed now holds no room over the whole horizon: the
/// reading cannot say when it opens again.
fn room(a: &Account, window_full: f64) -> Room {
    let q = &a.q;
    let open = if q.open { 1.0 } else { 0.0 };
    let inside = |t: f64| (t > EPS && t < H).then_some(t);
    let tf = if q.tf > 0.0 { q.tf } else { q.t };
    let week = epochs(&cuts(&[Some(0.0), inside(q.t), Some(H)]), |k| open * if k == 0 { q.r } else { 1.0 });
    let fable = epochs(&cuts(&[Some(0.0), inside(tf), inside(q.t), Some(H)]), |k| open * if k == 0 { q.f } else { window_full })
        .into_iter()
        .map(|e| (e, week.iter().position(|w| e.from < w.to - 1e-9).unwrap_or(week.len() - 1)))
        .collect();
    Room { week, fable }
}

/// A pinned pane: its index among the run's panes and its rates.
type Pinned = (usize, [f64; 2]);

/// Draws `panes` from `rm` until each is refused or the week renews;
/// `freed[i]` gets when pane `i` is freed and whether by a refusal.
/// Returns what was drawn.
fn pin(rm: &mut Room, panes: &[Pinned], freed: &mut [(f64, bool)]) -> f64 {
    let end = rm.week[0].to;
    let mut active: Vec<bool> = vec![true; panes.len()];
    let (mut t, mut k, mut drawn) = (0.0, 0, 0.0);
    let (mut r, mut f) = (rm.week[0].cap, rm.fable[0].0.cap);
    let mut refuse = |t: f64, active: &mut [bool], fable_only: bool| {
        for (n, (i, x)) in panes.iter().enumerate() {
            if active[n] && (!fable_only || x[0] > 0.0) {
                active[n] = false;
                freed[*i] = (t, true);
            }
        }
    };
    while t < end - 1e-12 {
        let rate = |c: usize| panes.iter().zip(&active).filter(|(_, on)| **on).map(|((_, x), _)| x[c]).sum::<f64>();
        let (a, b) = (rate(0), rate(1));
        if r <= EPS && a + b > 0.0 {
            refuse(t, &mut active, false);
            break;
        }
        if f <= EPS && a > 0.0 {
            refuse(t, &mut active, true);
            continue;
        }
        if a + b <= 0.0 {
            break;
        }
        let fe = rm.fable[k].0.to.min(end);
        let dt = (fe - t).min(r / (a + b)).min(if a > 0.0 { f / a } else { f64::INFINITY });
        r -= (a + b) * dt;
        f -= a * dt;
        drawn += (a + b) * dt;
        t += dt;
        if t >= fe - 1e-12 && fe < end {
            rm.fable[k].0.cap = f.max(0.0);
            k += 1;
            f = rm.fable[k].0.cap;
        }
    }
    rm.fable[k].0.cap = f.max(0.0);
    rm.week[0].cap = r.max(0.0);
    for (n, (i, _)) in panes.iter().enumerate() {
        if active[n] {
            freed[*i] = (end, false);
        }
    }
    drawn
}

/// The most free demand the rooms serve: `pieces` are (from, rates) of
/// each freed pane, `young` demand free from the start.
fn free(rooms: &[Room], pieces: &[(f64, [f64; 2])], young: [f64; 2]) -> f64 {
    let mut pts: Vec<Option<f64>> = vec![Some(0.0), Some(H)];
    for rm in rooms {
        pts.extend(rm.fable.iter().map(|(e, _)| Some(e.from)));
    }
    pts.extend(pieces.iter().map(|(at, _)| (*at < H).then_some(*at)));
    let c = cuts(&pts);
    let segs = c.len() - 1;
    let nf: usize = rooms.iter().map(|r| r.fable.len()).sum();
    let nw: usize = rooms.iter().map(|r| r.week.len()).sum();
    let (src, sink) = (0, 1);
    let dem = |cl: usize, s: usize| 2 + 2 * s + cl;
    let fin = 2 + 2 * segs;
    let win = fin + 2 * nf;
    let mut g = Flow::new(win + nw);
    let (mut fbase, mut wbase) = (Vec::new(), Vec::new());
    let (mut kf, mut kw) = (0, 0);
    for rm in rooms {
        wbase.push(kw);
        for e in &rm.week {
            g.edge(win + kw, sink, e.cap);
            kw += 1;
        }
        fbase.push(kf);
        for (e, w) in &rm.fable {
            g.edge(fin + 2 * kf, fin + 2 * kf + 1, e.cap);
            g.edge(fin + 2 * kf + 1, win + wbase[wbase.len() - 1] + w, f64::INFINITY);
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
            if let Some(e) = rm.week.iter().position(|e| e.from <= mid && mid < e.to) {
                g.edge(dem(1, s), win + wbase[j] + e, f64::INFINITY);
            }
        }
    }
    g.max(src, sink)
}

/// What one scenario comes to: the demand over the horizon, what is
/// served of it, and the panes refused (by index) with when.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub demand: f64,
    pub served: f64,
    pub refused: Vec<(usize, f64)>,
}

/// One scenario: `panes` are (account id, rates); a pane on no account
/// of `accounts` is free from the start.
pub fn run(accounts: &[Account], window_full: f64, panes: &[(u8, [f64; 2])], young: [f64; 2], resets: [f64; 2]) -> Outcome {
    let mut rooms: Vec<Room> = accounts.iter().map(|a| room(a, window_full)).collect();
    let mut freed = vec![(0.0, false); panes.len()];
    let mut drawn = 0.0;
    for (j, a) in accounts.iter().enumerate() {
        let mine: Vec<Pinned> = panes.iter().enumerate().filter(|(_, p)| p.0 == a.q.id).map(|(i, p)| (i, p.1)).collect();
        if !mine.is_empty() {
            drawn += pin(&mut rooms[j], &mine, &mut freed);
        }
    }
    if resets[0] + resets[1] > EPS {
        let week = Epoch { cap: resets[0] + resets[1] * WINDOW_RESET_WEEK, from: 0.0, to: H };
        rooms.push(Room { week: vec![week], fable: vec![(Epoch { cap: (resets[0] + resets[1]) * window_full, ..week }, 0)] });
    }
    let pieces: Vec<(f64, [f64; 2])> = panes.iter().zip(&freed).map(|(p, f)| (f.0, p.1)).collect();
    let served = drawn + free(&rooms, &pieces, young);
    let demand = H * (young[0] + young[1] + panes.iter().map(|p| p.1[0] + p.1[1]).sum::<f64>());
    let refused = freed.iter().enumerate().filter(|(_, f)| f.1 && f.0 < H).map(|(i, f)| (i, f.0)).collect();
    Outcome { demand, served, refused }
}
