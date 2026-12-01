//! Which panes are on the wrong kind of room, and the accounts each could
//! go to: decided from one scan's facts, touching nothing.
//!
//! An account's week left splits into what Fable can still use (`Φ`) and
//! what only the other models can (`N`).  A Fable pane on an account
//! whose Fable room runs out before it renews, at the speed the panes on
//! it use it, could go where Fable lasts far longer; a plain pane could
//! go where `N` holds it until the renewal, so the `Φ` it would have
//! eaten stays for the Fable panes.  Two accounts alike offer each other
//! nothing: a target has to last `GAIN` times as long as staying.  Whether
//! a move is worth making is level 2's objective (`level2::value`).

use crate::quota::choose::Mover;
use crate::quota::{Class, EPS, Load, Quant, plain_lasts};

/// A target must let the pane run this many times as long as staying.
pub const GAIN: f64 = 2.0;
/// And at least this many hours longer.
pub const GAIN_H: f64 = 1.0;

/// Why a pane moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// A Fable pane whose account's Fable room runs out before it renews.
    Fable,
    /// A plain pane eating `Φ` some Fable pane needs, or running its
    /// account short.
    Plain,
}

impl Need {
    /// The word a `moved` line gives as its reason.
    pub fn word(self) -> &'static str {
        match self {
            Need::Fable => "room_fable",
            Need::Plain => "room_plain",
        }
    }
}

fn window_renews(q: &Quant) -> f64 {
    if q.tf > 0.0 { q.tf } else { q.t }
}

/// Hours Fable keeps running on `q` under `load`, the week and the
/// Fable window both.
pub fn fable_hours(q: &Quant, load: &Load) -> f64 {
    let week = if load.total() > 0.0 { q.r / load.total() } else { 1e9 };
    let window = if load.restricted > 0.0 { q.f.max(0.0) / load.restricted } else { 1e9 };
    week.min(window)
}

/// Fable on `q` stops before the window that stops it renews.
pub fn fable_short(q: &Quant, load: &Load) -> bool {
    let week = load.total() > 0.0 && q.r / load.total() < q.t;
    let window = load.restricted > 0.0 && q.f.max(0.0) / load.restricted < window_renews(q);
    week || window
}

/// Hours the plain panes on `q` last on `N` alone.
pub fn plain_hours(q: &Quant, load: &Load) -> f64 {
    plain_lasts(q.n(), load, 0.0)
}

/// The plain panes on `q` run past `N` before the week renews.
pub fn plain_short(q: &Quant, load: &Load) -> bool {
    load.plain > 0.0 && plain_hours(q, load) < q.t
}

fn with(load: &Load, m: Mover, sign: f64) -> Load {
    let mut l = *load;
    l.add_mover(m, sign);
    l
}

/// Some Fable pane runs short of Fable where it is.
pub fn fable_wanted(accounts: &[Quant], loads: &[Load]) -> bool {
    accounts.iter().zip(loads).any(|(q, l)| l.restricted > EPS && fable_short(q, l))
}

/// The accounts pane `m` on `accounts[i]` would do better on, best first,
/// and why it would go; `None` when it is fine where it is.
pub fn targets(accounts: &[Quant], loads: &[Load], i: usize, m: Mover, wanted: bool) -> Option<(Need, Vec<u8>)> {
    let (here, load) = (&accounts[i], &loads[i]);
    let others = accounts.iter().zip(loads).filter(|(q, _)| q.id != here.id && q.accepts(m.class) && !q.stale);
    let mut scored: Vec<(f64, u8)> = match m.class {
        Class::Restricted => {
            if !fable_short(here, load) {
                return None;
            }
            let stay = fable_hours(here, load);
            others
                .filter(|(q, _)| q.phi() > EPS)
                .map(|(q, l)| (fable_hours(q, &with(l, m, 1.0)), q, l))
                .filter(|(h, q, l)| !fable_short(q, &with(l, m, 1.0)) || (*h >= GAIN * stay && *h >= stay + GAIN_H))
                .map(|(h, q, _)| (h, q.id))
                .collect()
        }
        Class::Plain => {
            let account_short = load.total() > 0.0 && here.r / load.total() < here.t;
            if !plain_short(here, load) || !(account_short || (wanted && here.phi() > EPS)) {
                return None;
            }
            let stay = plain_hours(here, load);
            others
                .map(|(q, l)| (plain_hours(q, &with(l, m, 1.0)), q))
                .filter(|(h, q)| *h >= q.t || (*h >= GAIN * stay && *h >= stay + GAIN_H))
                .map(|(_, q)| (q.n(), q.id))
                .collect()
        }
    };
    if scored.is_empty() {
        return None;
    }
    marspot_sort::by(&mut scored, |a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    let need = if m.class == Class::Restricted { Need::Fable } else { Need::Plain };
    Some((need, scored.into_iter().map(|(_, id)| id).collect()))
}

#[cfg(test)]
#[path = "spread_tests.rs"]
mod tests;
