//! A move onto week that would lapse, priced the way a restart is: the
//! week of the target that lapses at its renewal and that the pane would
//! use there before it, one for one, against the prompt cache the
//! restart rewrites and, in the middle of a turn, the reply it cuts.
//!
//! What the pane would use there is its own speed until the target
//! renews, as far as the target's five-hour windows leave room once the
//! panes there are served (those this scan already moved there count),
//! and no more than lapses there without it: `forecast` runs both.  The
//! pane stays past the renewal, as long as the objective assumes a
//! placed pane stays, so what it saves is counted over that stay at
//! every renewal, week and restricted window alike, less what its own
//! account then lapses without it.  Background shells and subagents the
//! restart ends use no quota and are priced at nothing; the session is
//! told they were ended and to start them again.
//!
//! Such a pane stays past the target's renewal, so the target's
//! five-hour windows must carry it until the window running then ends.
//!
//! A pane resting at a turn boundary moves by the one objective
//! (`waste`); one between turns with background work running, or in a
//! turn with no turn end for `TURN_GAP_H`, moves only when the week it
//! saves beats this cost.

use super::choose::{MUST_LAST_H, Mover};
use super::replay::{Inputs, Kind, Why};
use super::rest::{BAND_COOLDOWN_H, BAND_PER_HOUR, MOVES_PER_WEEK, NO_RETURN_H};
use super::waste::{PARAMS, Params, STAYS, added, best, forecast, past_last, span_h, switch_cost};
use super::{Class, EPS, FIVE_H, Load, Quant, fill};

/// A pane in its turn is moved only once it has written no turn end
/// for this long, hours.
pub const TURN_GAP_H: f64 = 1.0;

/// What a pane `m` on `q` for `stay_h` keeps from lapsing there, week
/// and restricted window, at every renewal of the objective's span,
/// with `load` there besides; less than nothing where it takes week
/// the panes there would have used.
fn kept(q: &Quant, load: &Load, m: Mover, kappa: Option<f64>, stay_h: f64) -> f64 {
    let span = span_h(&PARAMS);
    forecast(q, load, None, kappa, span).waste() - forecast(q, load, Some((m, stay_h)), kappa, span).waste()
}

/// What moving `m` from `accounts[hi]` to `accounts[to]` saves of the
/// quota lapsing at their renewals, weeks; `others` leave `m` out.  The
/// pane stays on the target past its renewal, as long as a placed pane
/// is assumed to stay (the objective's stays around `PARAMS.stay_h`),
/// and its own account goes without it as long.
pub fn saved(accounts: &[Quant], others: &[Load], m: Mover, hi: usize, to: usize, kappa: Option<f64>) -> f64 {
    let each = STAYS.iter().map(|k| {
        let stay = PARAMS.stay_h * k;
        kept(&accounts[to], &others[to], m, kappa, stay) - kept(&accounts[hi], &others[hi], m, kappa, stay)
    });
    each.sum::<f64>() / STAYS.len() as f64
}

/// Without the pane, `q` leaves week to lapse at its next renewal.
fn lapses(q: &Quant, load: &Load, kappa: Option<f64>) -> bool {
    forecast(q, load, None, kappa, q.t).w7 > EPS
}

/// What the restart costs `m`, weeks: the rewrite, and in a turn the
/// reply it cuts (`drive::input::in_flight`).
pub fn cost(m: Mover, working: bool) -> f64 {
    let cut = if working { crate::sched::drive::input::in_flight([m.a(), m.b()]) } else { 0.0 };
    switch_cost(m.class, m.tokens) + cut
}

/// The five-hour windows of `q` serve `load` with `m` added until the
/// window running when its week renews ends: a pane that ended work to
/// come stays past the renewal, and the window refusing it there would
/// cost a second restart.
fn carried_past(q: &Quant, load: &Load, m: Mover) -> bool {
    q.five.is_none_or(|w| {
        let past = if q.t <= w.renews_h { w.renews_h } else { w.renews_h + FIVE_H * ((q.t - w.renews_h) / FIVE_H).ceil() };
        w.carries(load.total() + m.rate, past)
    })
}

/// Moving the pane `i` decides about to `to` saves more week than the
/// restart costs it, in its turn (`working`) or between turns.
pub fn pays(i: &Inputs, to: u8, working: bool) -> bool {
    let pos = |id: u8| i.accounts.iter().position(|q| q.id == id);
    let (Some(hi), Some(ti)) = (pos(i.here), pos(to)) else { return false };
    let mut others = i.loads.clone();
    if !matches!(i.kind, Kind::Out { .. } | Kind::New { .. }) {
        others[hi].add_mover(i.mover, -1.0);
    }
    carried_past(&i.accounts[ti], &others[ti], i.mover) && saved(&i.accounts, &others, i.mover, hi, ti, i.kappa) > cost(i.mover, working)
}

/// Where a pane in a turn with no turn end for `TURN_GAP_H` goes: of the
/// accounts that leave week to lapse at their renewal, the one where it
/// saves most beyond the restart's cost,
/// among those that take it, carry it in their five-hour windows and do
/// not refuse it within the must-move horizon; past the day's or the
/// hour's moves only a rationed stock still being filled.
#[allow(clippy::too_many_arguments)] // one decision's inputs, each a separate piece
pub fn busy(accounts: &[Quant], loads: &[Load], m: Mover, here: u8, kappa: Option<f64>, kind: &Kind, moves_day: usize, p: &Params) -> Option<(u8, Why)> {
    let Kind::Busy { since_boundary_h, since_move_h, left, band_last_hour, stale_feed, keeps_restricted, moves_week } = kind else { return None };
    if *since_boundary_h < TURN_GAP_H || *stale_feed || *moves_week >= MOVES_PER_WEEK || since_move_h.is_some_and(|h| h < BAND_COOLDOWN_H) {
        return None;
    }
    let capped = moves_day >= p.per_day || *band_last_hour >= BAND_PER_HOUR;
    let hi = accounts.iter().position(|q| q.id == here)?;
    let returning = |id: u8| left.iter().any(|(l, h)| *l == id && *h < NO_RETURN_H);
    let allow = |q: &Quant| !q.stale && !returning(q.id) && !(*keeps_restricted && m.class == Class::Plain && q.phi() <= EPS) && (!capped || fill::fills(accounts, loads, q.id));
    let mut others = loads.to_vec();
    others[hi].add_mover(m, -1.0);
    let open = accounts.iter().enumerate().filter(|(i, q)| *i != hi && q.accepts(m.class) && allow(q) && lapses(q, &others[*i], kappa) && carried_past(q, &others[*i], m)).map(|(i, _)| i).collect();
    let price = cost(m, true);
    let gains: Vec<(usize, f64, bool)> = past_last(accounts, m.class, kappa, open)
        .into_iter()
        .filter(|i| !added(&accounts[*i], &others[*i], m, kappa, MUST_LAST_H, p).refuses)
        .map(|i| (i, saved(accounts, &others, m, hi, i, kappa) - price, false))
        .filter(|(_, g, _)| *g > 0.0)
        .collect();
    let i = best(accounts, &others, m, &gains, |g| -g)?;
    Some((accounts[i].id, Why::LapseWorking))
}

#[cfg(test)]
#[path = "lapse_tests.rs"]
mod tests;
