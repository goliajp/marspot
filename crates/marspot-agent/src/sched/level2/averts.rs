//! Whether a plan is taken for refusing fewer panes alone, when it
//! gains neither the money nor the stall asked of a switch.

use super::grid::Grid;
use super::search::NOISE;
use super::{Input, Sched, Totals};

/// A switch the standing plan lacks is taken for averting a refusal
/// alone only for panes drawing at least this, weeks an hour: a quarter
/// of a new pane's rate (`quota::RHO0`).
pub(super) const AVERTS_DRAW: f64 = crate::quota::RHO0 / 4.0;

/// `s` refuses fewer panes than `base` for no more money and less stall,
/// with every pane it moves switching inside `EXEMPT_H` of its account's
/// deadline (`soon`), no more of the restricted window lapsing inside the
/// horizon, and no pane it moves the last off an account.  A refusal pays
/// the same rewrite a switch does, so what a switch averting one saves
/// is the refusal's stall less its own, under the quarter hour asked of a
/// switch for stall alone; it is still taken, since a refusal is the loss
/// the user sees.  But the last pane off an account that renews past the
/// horizon stays and is refused: leaving at the switch's deadline, a
/// point and a reading early, strands what is left there (the week, and
/// the restricted window with it) for nobody to use before the renewal.
///
/// Against a standing plan (`standing`), every pane it moves also draws
/// at least `AVERTS_DRAW`: a pane barely in use stalls little at its
/// refusal, and moving it now fixes its account an hour or two before
/// the refusal would, while later passes can still place it where the
/// money says.
pub(super) fn averts(input: &Input, g: &Grid, (s, c): (&[Sched], &Totals), (base, b): (&[Sched], &Totals), soon: impl Fn(usize) -> bool, standing: bool) -> bool {
    let fewer = c.money <= b.money + NOISE && c.refusals < b.refusals && c.eff < b.eff - NOISE;
    let n = input.panes.len().min(s.len()).min(base.len());
    let moved = || (0..n).filter(|&p| s[p] != base[p] && s[p].n > 0);
    // another pane on the account stays there longer and uses it up
    let behind = |p: usize, j: usize| (0..n).any(|q| q != p && g.on[q] == Some(j) && (s[q].n == 0 || s[q].hops[0].at > s[p].hops[0].at));
    let leaves = |p: usize| g.on[p].is_none_or(|j| g.renews[j].is_some() || behind(p, j));
    let draws = |p: usize| !standing || input.panes[p].speed[0] + input.panes[p].speed[1] >= AVERTS_DRAW;
    fewer && moved().next().is_some() && moved().all(|p| soon(p) && leaves(p) && draws(p)) && c.lapsed_window <= b.lapsed_window + NOISE
}
