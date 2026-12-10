//! A set of schedules run forward over the pane horizon.
//!
//! Week left at a renewal inside the horizon lapses and is paid for
//! whether or not level 1 finds the fleet short there: level 1 can
//! spread demand over the accounts at will, the panes cannot, and
//! putting the quota that lapses first to use is never worse in the
//! fluid plan.  Week the loads at the end of the horizon leave unused
//! at a renewal within the next two days is paid for the same way.
//!
//! Inside a segment every rate is constant; where an account's week or
//! restricted window empties the segment is split there.  A pane on an
//! account that can no longer serve it is refused: it pays its rewrite
//! and a quarter of a stall hour, and the refusal path places it as the
//! live rule does (`refuse`); with none left its demand goes unserved.  A plain pane's restricted use on an account whose
//! window is spent falls to the other models.  Demand below pane level
//! sits on the account with the most room for its class and is not
//! moved.
//!
//! An account with a five-hour window serves no more than the window
//! holds (`five`): its panes wait while it is spent.  Demand no account
//! serves, waiting or refused with nowhere to go, is paid a point a point.

use super::ctx::Ctx;
use super::objective::{Run, speeds_at};
use super::placed::Placed;
use super::window::kind;
use super::{H2, Sched, Totals};
use crate::quota::EPS;

mod five;
mod refuse;

pub(super) use five::Window;

/// A renewal this soon after the horizon is near enough for the loads
/// at its end to say what lapses there, hours.
const LAPSE_AFTER_H: f64 = 3.0 * H2;
/// An account's load is to be worked out afresh.
const DIRTY: u8 = u8::MAX;

/// Buffers for runs, reused.
pub(super) struct Sim {
    r: Vec<f64>,
    f: Vec<f64>,
    pub plain: Vec<f64>,
    renewed: Vec<bool>,
    /// Per account, its restricted window renewed inside the run.
    renewed_f: Vec<bool>,
    load: Vec<[f64; 2]>,
    /// Per account, its five-hour window.
    five: Vec<Window>,
    /// Per account, the week that lapsed at its renewal in the last run.
    pub lapsed: Vec<f64>,
    /// Per account, what its load was last worked out from besides the
    /// panes on it (`key`), `DIRTY` once a pane moved on or off it.
    known: Vec<u8>,
    at: Placed,
    /// Per pane, it is on the account its schedule last moved it to.
    moved: Vec<bool>,
    /// Panes refused at one moment, and the accounts that take each
    /// class then, reused.
    due: Vec<usize>,
    open_to: [Vec<usize>; 2],
    /// Per account, when it first stopped serving, hours.
    pub empty: Vec<Option<f64>>,
    /// Refusals: pane index, hours.
    pub refused: Vec<(usize, f64)>,
    /// Per segment and account at the segment's start: week left,
    /// restricted window left, plain use so far.
    pub trace: Vec<[f64; 3]>,
    pub runs: usize,
    /// The last run's sums toward the objective J.
    pub j: Run,
}

impl Sim {
    pub fn new(c: &Ctx) -> Sim {
        let n = c.input.accounts.len();
        Sim { r: vec![0.0; n], f: vec![0.0; n], plain: vec![0.0; n], renewed: vec![false; n], renewed_f: vec![false; n], load: vec![[0.0; 2]; n], five: vec![Window::NONE; n], lapsed: vec![0.0; n], known: vec![DIRTY; n], at: Placed::new(n), moved: Vec::new(), due: Vec::new(), open_to: [Vec::new(), Vec::new()], empty: vec![None; n], refused: Vec::new(), trace: Vec::new(), runs: 0, j: Run::default() }
    }

    fn reset(&mut self, c: &Ctx, scheds: &[Sched], band: usize) {
        for (j, a) in c.input.accounts.iter().enumerate() {
            self.r[j] = a.q.r.max(0.0);
            self.f[j] = a.q.f.max(0.0);
            self.plain[j] = 0.0;
            self.renewed[j] = false;
            self.renewed_f[j] = false;
            self.empty[j] = None;
            self.five[j] = Window::of(a.q.five);
            self.lapsed[j] = 0.0;
        }
        self.at.reset(c.input, &c.grid.on, scheds, band);
        self.moved.clear();
        self.moved.resize(c.input.panes.len(), false);
        self.known.iter_mut().for_each(|k| *k = DIRTY);
        self.refused.clear();
        self.trace.clear();
        self.j = Run::default();
    }

    fn phi(&self, j: usize) -> f64 {
        phi_of(self.f[j], self.r[j])
    }

    fn serves(&self, c: &Ctx, j: usize, restricted: bool) -> bool {
        c.open[j] && self.r[j] > EPS && (!restricted || self.phi(j) > EPS)
    }

    /// What an account's load depends on besides the panes on it: its
    /// restricted window and its week each still hold some.
    fn key(&self, j: usize) -> u8 {
        u8::from(self.phi(j) > EPS) | u8::from(self.r[j] > EPS) << 1
    }

    /// The loads at the run's band, from the sums kept as panes move;
    /// an account is worked out again only when what it depends on changed.
    fn loads(&mut self, c: &Ctx) {
        for j in 0..self.load.len() {
            if self.known[j] != self.key(j) {
                self.load_of(c, j);
            }
        }
    }

    /// Pane `k` moves to `to`.
    fn place(&mut self, c: &Ctx, k: usize, to: Option<usize>) {
        if let Some(j) = self.at.on[k] {
            self.known[j] = DIRTY;
        }
        if let Some(j) = to {
            self.known[j] = DIRTY;
        }
        self.at.place(c.input, k, to);
    }

    /// The loads at `band`, every pane summed.
    fn loads_at(&mut self, c: &Ctx, band: usize) {
        self.load.iter_mut().for_each(|l| *l = [0.0; 2]);
        for (k, p) in c.input.panes.iter().enumerate() {
            let Some(j) = self.at.on[k] else { continue };
            let s = speeds_at(p, band);
            if self.phi(j) > EPS {
                self.load[j][0] += s[0];
                self.load[j][1] += s[1];
            } else {
                self.load[j][1] += s[0] + s[1];
            }
        }
        self.young(c);
    }

    fn young(&mut self, c: &Ctx) {
        for (cl, j) in c.young_on.iter().enumerate() {
            if let Some(j) = *j
                && self.serves(c, j, cl == 0)
            {
                self.load[j][cl] += c.input.young[cl];
            }
        }
    }

    /// Runs `scheds` at the level (`band` 0), the high band (1) or the low
    /// band (2, `objective::LOW`).
    pub fn run(&mut self, c: &Ctx, scheds: &[Sched], band: usize) -> Totals {
        self.runs += 1;
        self.reset(c, scheds, band);
        let mut t = Totals::default();
        let g = c.grid;
        for s in 0..g.segs() {
            self.renew(c, s, &mut t);
            self.hops(c, s, &mut t);
            for (((&r, &f), &plain), &open) in self.r.iter().zip(&self.f).zip(&self.plain).zip(&c.open) {
                let serving = if open { r } else { 0.0 };
                self.trace.push([serving, phi_of(f, r).min(serving), plain]);
            }
            let (mut at, end) = (g.cuts[s], g.cuts[s + 1]);
            loop {
                self.refuse(c, at, band, &mut t);
                if at >= end - 1e-12 {
                    break;
                }
                self.five_renew(at);
                self.loads(c);
                let mut dt = self.five_step(at, end - at);
                for ((&[a, b], &r), &f) in self.load.iter().zip(&self.r).zip(&self.f) {
                    let phi = phi_of(f, r);
                    if a > 0.0 && phi > EPS {
                        dt = least(dt, phi / a);
                    }
                    if a + b > 0.0 && r > EPS {
                        dt = least(dt, r / (a + b));
                    }
                }
                self.price_use(c, at, dt);
                let waited = self.consume(dt);
                t.unserved += self.unserved(c) * dt + waited;
                self.j.waited_att += self.at.lost_attended(c.input) * dt;
                at += dt;
            }
        }
        self.finish(c, &mut t);
        t
    }

    /// After a run at the high band, hours account `j` goes on serving
    /// past the horizon at the loads the horizon ends with; `None` when
    /// nothing draws on it.
    pub fn lasts_after(&mut self, c: &Ctx, j: usize) -> Option<f64> {
        self.loads_at(c, 1);
        let [a, b] = self.load[j];
        let mut h = if a + b > 0.0 { self.r[j] / (a + b) } else { f64::INFINITY };
        if a > 0.0 {
            h = least(h, self.phi(j) / a);
        }
        (c.open[j] && h.is_finite()).then_some(h)
    }

    fn renew(&mut self, c: &Ctx, s: usize, t: &mut Totals) {
        for j in 0..self.r.len() {
            if c.grid.renews[j] == Some(s) && !self.renewed[j] {
                t.lapsed += self.r[j].max(0.0);
                self.lapsed[j] = self.r[j].max(0.0);
                self.j.lapsed_w += self.r[j].max(0.0);
                self.j.lapsed_v += self.f[j].max(0.0);
                t.lapsed_window += self.phi(j);
                self.r[j] = 1.0;
                self.f[j] = c.input.window_full;
                self.renewed[j] = true;
            } else if c.grid.renews_f[j] == Some(s) && !self.renewed[j] {
                self.j.lapsed_v += self.f[j].max(0.0);
                t.lapsed_window += self.phi(j);
                self.f[j] = c.input.window_full;
                self.renewed_f[j] = true;
            }
        }
    }

    fn hops(&mut self, c: &Ctx, s: usize, t: &mut Totals) {
        while let Some((k, to)) = self.at.due(s) {
            if self.at.on[k] == Some(to) {
                continue;
            }
            let p = &c.input.panes[k];
            let dead = self.at.on[k].map_or(H2, |j| c.deadline[j]);
            let kd = kind(p, c.grid.cuts[s], dead);
            t.rewrites += p.rewrite + c.input.limits.switch_extra;
            if kd.notice() {
                t.lost_work += p.lost_work;
            }
            t.eff += kd.stall();
            t.switches += 1;
            self.j.switch_rw += p.rewrite;
            self.j.switch_speed += p.speed[0] + p.speed[1];
            self.j.switch_lost += p.lost_work;
            self.j.switches += 1;
            self.place(c, k, Some(to));
            self.moved[k] = true;
        }
    }

    /// The use from `at` for `dt` at the room's shadow prices.
    fn price_use(&mut self, c: &Ctx, at: f64, dt: f64) {
        let Some(p) = c.prices else { return };
        for (j, &[a, b]) in self.load.iter().enumerate() {
            if self.five[j].spent() {
                continue;
            }
            let [pf, pp] = p.at(j, at);
            self.j.class_cost += (a * pf + b * pp) * dt;
        }
    }

    /// The loads drawn for `dt`; returns what waits on a spent
    /// five-hour window meanwhile, weeks.
    fn consume(&mut self, dt: f64) -> f64 {
        let mut waited = 0.0;
        let accounts = self.r.iter_mut().zip(&mut self.f).zip(&mut self.plain).zip(&self.load).zip(&self.renewed).zip(&mut self.five);
        for (((((r, f), plain), &[a, b]), &renewed), w) in accounts {
            if w.spent() {
                waited += (a + b) * dt;
                continue;
            }
            w.left -= (a + b) * dt;
            *r -= (a + b) * dt;
            *f -= a * dt;
            if !renewed {
                *plain += b * dt;
            }
            if *r < EPS {
                *r = 0.0;
            }
        }
        waited
    }

    fn unserved(&mut self, c: &Ctx) -> f64 {
        let lost = self.at.lost(c.input);
        let young: f64 = (0..2).filter(|&cl| c.young_on[cl].is_none_or(|j| !self.serves(c, j, cl == 0))).map(|cl| c.input.young[cl]).sum();
        lost + young
    }

    fn finish(&mut self, c: &Ctx, t: &mut Totals) {
        self.loads_at(c, 0);
        for (j, a) in c.input.accounts.iter().enumerate() {
            if !self.renewed[j] && a.q.t > H2 && a.q.t <= LAPSE_AFTER_H && a.q.open {
                let [x, y] = self.load[j];
                // no faster than its five-hour window refills
                let rate = a.q.five.map_or(x + y, |w| (x + y).min(w.fill()));
                t.lapse_after += (self.r[j] - rate * (a.q.t - H2)).max(0.0);
            }
            let phi = self.phi(j);
            t.left_value += phi * a.price[0] + (self.r[j] - phi).max(0.0) * a.price[1];
            t.reserve_taken += (self.plain[j] - a.spare).max(0.0);
        }
        self.j.left_value = t.left_value;
        t.money = t.lapsed + t.lapse_after + c.input.pi * t.reserve_taken + t.rewrites + t.lost_work + t.refused + t.unserved - t.left_value;
    }
}

/// What of the restricted window can still be used: the window, but no
/// more than the week.  Plain comparisons: nothing here is ever NaN.
#[inline]
fn phi_of(f: f64, r: f64) -> f64 {
    let m = if f < r { f } else { r };
    if m > 0.0 { m } else { 0.0 }
}

#[inline]
fn least(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}
