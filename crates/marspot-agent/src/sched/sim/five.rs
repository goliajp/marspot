//! The worlds whose accounts have a five-hour window besides the week
//! and the Fable window: a rate limit every model draws on, a point of
//! work a point of the window, refilled whole every five hours.
//!
//! A world names what share of the windowed accounts have one (drawn from
//! the world's own stream, as is where each one's five hours start) and
//! how big a full window is.  A window is spent from the margin the
//! shell reads as spent (98%): the shell turns panes away from there
//! on, so its account answers no pane from there until it renews, and
//! the feed reads it closed from the same moment.  The feed gives the
//! window's share used and its end as the shell's feed does.  A world
//! with no five-hour window plays as before: nothing here runs.

use super::r#gen::rng::Stream;
use super::state::State;
use super::world::{BASE, World};
use crate::quota::{FiveHour, Quant};
use crate::sched::level2::v5::{FIVE_FULL, Five, Fives};

const EPS: f64 = 1e-12;
pub const FIVE_S: i64 = 5 * 3600;
/// The share used the shell reads as spent.
const SPENT: f64 = 0.98;

/// How a world's five-hour windows are made.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FiveWorld {
    /// Of the windowed accounts, the share that have one, rounded up.
    pub share: f64,
    /// A full window, weeks.
    pub full: f64,
}

/// The five-hour variants of the base world: half the accounts with the
/// window as measured, and every account with half of it.
pub const WORLDS: [World; 2] = [World { name: "5h", ..BASE }, World { name: "5h-tight", ..BASE }];

pub fn of_world(name: &str) -> Option<FiveWorld> {
    match name {
        "5h" => Some(FiveWorld { share: 0.5, full: FIVE_FULL }),
        "5h-tight" => Some(FiveWorld { share: 1.0, full: FIVE_FULL / 2.0 }),
        _ => None,
    }
}

/// One account's window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Acct {
    pub left: f64,
    /// When the running window ends, simulated seconds.
    pub renew: i64,
    pub full: f64,
}

/// Gives the accounts of `st` their windows: `w.share` of them, drawn,
/// each starting at a drawn moment of its first five hours.
pub fn init(st: &mut State, w: &FiveWorld, world: &str, seed: u64) {
    let n = st.windowed.len();
    let want = ((n as f64 * w.share).ceil() as usize).min(n);
    let mut s = Stream::new(world, seed, "five");
    let mut left: Vec<usize> = (0..n).collect();
    st.five = vec![None; n];
    for _ in 0..want {
        let j = left.remove(s.below(left.len()));
        let renew = 1 + (s.uniform() * FIVE_S as f64) as i64;
        st.five[j] = Some(Acct { left: w.full, renew, full: w.full });
    }
}

/// A window as a record read it at its start: account, share used,
/// when it ends (simulated seconds).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Start {
    pub id: u8,
    pub used: f64,
    pub renew: i64,
}

/// Gives the accounts `list` names the window read, a full one being
/// the measured one; each renews whole every five hours from its end.
pub fn start(st: &mut State, list: &[Start]) {
    st.five = st.windowed.iter().map(|a| list.iter().find(|s| s.id == a.id).map(|s| Acct { left: (1.0 - s.used).clamp(0.0, 1.0) * FIVE_FULL, renew: s.renew, full: FIVE_FULL })).collect();
}

/// The windows on the readings today's rule is given, read at `at`, as
/// the shell's feed carries them.
fn show(st: &State, at: i64, quants: &mut [Quant]) {
    for (q, a) in quants.iter_mut().zip(&st.five) {
        q.five = a.map(|a| FiveHour { left: a.left, renews_h: (a.renew - at) as f64 / 3600.0, full: a.full });
    }
}

/// The first renewal after `st.now` and before `t1`.
pub fn due(st: &State, t1: i64) -> Option<i64> {
    st.five.iter().flatten().map(|a| a.renew).filter(|r| *r > st.now && *r < t1).min()
}

/// Every window ending by `t` renews whole.
pub fn renew(st: &mut State, t: i64) {
    for a in st.five.iter_mut().flatten() {
        while a.renew <= t {
            a.left = a.full;
            a.renew += FIVE_S;
        }
    }
}

/// What of a window is left to serve before the margin, weeks.
fn usable(a: &Acct) -> f64 {
    (a.left - (1.0 - SPENT) * a.full).max(0.0)
}

/// Of `x` weeks asked of account `j`, the share its window gives.
pub fn give(st: &State, j: usize, x: f64) -> f64 {
    match st.five.get(j).copied().flatten() {
        Some(a) if x > EPS => (usable(&a) / x).clamp(0.0, 1.0),
        _ => 1.0,
    }
}

/// Account `j`'s window is spent.
pub fn spent(st: &State, j: usize) -> bool {
    st.five.get(j).copied().flatten().is_some_and(|a| usable(&a) <= EPS)
}

/// Seconds until account `j`'s window runs out at `d` weeks an hour or
/// renews, whichever first; `None` with no window.
pub fn out_in(st: &State, j: usize, d: f64) -> Option<f64> {
    let a = st.five.get(j).copied().flatten()?;
    let renews = (a.renew - st.now) as f64;
    let runs_out = if d > EPS && usable(&a) > EPS { usable(&a) / d * 3600.0 } else { f64::INFINITY };
    Some(renews.min(runs_out))
}

/// The share of account `j`'s window used, in whole points.
fn used(a: &Acct) -> f64 {
    ((1.0 - a.left / a.full).clamp(0.0, 1.0) * 100.0).round() / 100.0
}

/// The feed's reading at `at`: an account whose window reads spent is
/// closed; the readings today's rule is given carry the windows, a made
/// world's as a record's; each window as read, its end in seconds.
pub fn read(st: &State, at: i64, quants: &mut [Quant], exact: &mut [Quant]) -> Vec<(u8, f64, i64, f64)> {
    show(st, at, quants);
    let mut out = Vec::new();
    for (j, a) in st.five.iter().enumerate() {
        let Some(a) = a else { continue };
        let u = used(a);
        if u >= SPENT {
            quants[j].open = false;
            exact[j].open = false;
        }
        out.push((st.windowed[j].id, u, a.renew, a.full));
    }
    out
}

/// The windows read at `at` as v5 plans them at `now`, as the shell's
/// `fives` does: an account read closed, its window spent, its week and
/// its Fable window left, is closed by its window alone.
pub fn plan(read: &[(u8, f64, i64, f64)], quants: &[Quant], now: i64) -> Fives {
    let list: Vec<Five> = read
        .iter()
        .map(|&(id, u, renew, full)| {
            let spent = u >= SPENT;
            let rest = quants.iter().find(|q| q.id == id).is_some_and(|q| !q.open && q.r > EPS && q.f > EPS);
            Five { id, left: if spent { 0.0 } else { (1.0 - u) * full }, renews_h: (renew - now) as f64 / 3600.0, full, only: spent && rest }
        })
        .collect();
    Fives::of(list)
}

#[cfg(test)]
#[path = "five_tests.rs"]
mod tests;
