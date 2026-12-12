//! One pass of the planner over a standing plan: a full search, or only
//! the standing structure re-timed and re-costed.
//!
//! A re-time on inputs that differ from the last re-anchored ones only
//! by the clock keeps the standing windows and refreshes the gains:
//! passed every two seconds or only at the moments `due` names, the
//! plan then stands the same, since a window re-anchored to the moment
//! of the pass would move with how often the plan is passed.

use std::hash::{Hash, Hasher};

use super::standing::{Ended, Standing, Verdict};
use super::grid::{Grid, OrderScratch};
use super::{Input, Plan, averts, evaluate, plan, search};

pub struct Pass {
    pub plan: Plan,
    /// What the full search did with the structure; `None` on a re-time.
    pub verdict: Option<Verdict>,
    pub ended: Ended,
}

/// The standing plan on `input`, with ended switches removed.  On a
/// re-time (`retime`), a switch whose window is not open keeps its gain
/// when it averts a refusal; a full search weighs the structure by every
/// gain worked out afresh.
fn timed(standing: &mut Standing, input: &Input, g: &Grid, now: i64, retime: bool) -> (Option<Plan>, Ended) {
    let kept: Vec<(u64, u8, f64, f64)> = if retime { standing.switches.iter().filter(|s| s.open_at > now).map(|s| (s.sid, s.order, s.gain, s.gain_eff)).collect() } else { Vec::new() };
    let first = standing.schedules(input, g, now).map(|s| search::evaluate_on(input, g, &s, &kept));
    let ended = standing.end(first.as_ref(), input, now);
    if ended.cancelled.is_empty() && ended.missed.is_empty() && first.is_some() {
        return (first, ended);
    }
    let again = standing.schedules(input, g, now).map(|s| search::evaluate_on(input, g, &s, &kept));
    (again, ended)
}

/// A full search from the standing plan; committed switches are kept
/// as they stand.
pub fn full(standing: &mut Standing, input: &Input, digest: u64, now: i64) -> Pass {
    full_on(&Grid::new(input), standing, input, digest, now)
}

/// As `full`, on the grid `g` of `input` already worked out.
pub fn full_on(g: &Grid, standing: &mut Standing, input: &Input, digest: u64, now: i64) -> Pass {
    let (timed, ended) = timed(standing, input, g, now, false);
    let mut cand = plan(input, timed.as_ref().map(|t| t.scheds.as_slice()));
    if let Some(t) = &timed {
        let committed: Vec<u64> = standing.committed(now).map(|s| s.sid).collect();
        let mut scheds = cand.scheds.clone();
        let mut forced = false;
        for (p, pane) in input.panes.iter().enumerate() {
            if committed.contains(&pane.sid) && scheds[p] != t.scheds[p] {
                scheds[p] = t.scheds[p];
                forced = true;
            }
        }
        if forced {
            let (mode, active, charge) = (cand.mode, cand.active, cand.charge);
            cand = evaluate(input, &scheds);
            (cand.mode, cand.active, cand.charge) = (mode, active, charge);
        }
    }
    let soon = |p: usize| cand.switches.iter().any(|s| s.sid == input.panes[p].sid && s.order == 0 && s.exempt);
    let averts = timed.as_ref().is_some_and(|t| averts::averts(input, g, (&cand.scheds, &cand.totals), (&t.scheds, &t.totals), soon, true));
    let verdict = standing.weigh(&cand, timed.as_ref(), averts, digest, now);
    standing.anchored = Some(still(input));
    let mut plan = match (&verdict, timed) {
        (Verdict::Kept { .. }, Some(t)) => t,
        _ => cand,
    };
    #[cfg(test)]
    {
        plan = standing.delay_plan(plan);
    }
    standing.held_windows(&mut plan, now);
    Pass { plan, verdict: Some(verdict), ended }
}

/// The standing structure re-timed; `None` when it no longer holds and
/// a full search is due.
pub fn retime(standing: &mut Standing, input: &Input, now: i64) -> Option<Pass> {
    retimed(standing, input, now).ok()
}

/// The standing structure re-timed, or, when it no longer holds, the
/// switches the attempt ended: a full search that follows reports them.
pub fn retimed(standing: &mut Standing, input: &Input, now: i64) -> Result<Pass, Ended> {
    retimed_on(&Grid::new(input), standing, input, now)
}

/// As `retimed`, on the grid `g` of `input` already worked out.
pub fn retimed_on(g: &Grid, standing: &mut Standing, input: &Input, now: i64) -> Result<Pass, Ended> {
    let (timed, ended) = timed(standing, input, g, now, true);
    let Some(mut plan) = timed else { return Err(ended) };
    let still = still(input);
    if standing.anchored == Some(still) {
        standing.carry(&plan);
    } else {
        standing.retime(&plan, now);
        standing.anchored = Some(still);
    }
    #[cfg(test)]
    {
        plan = standing.delay_plan(plan);
    }
    standing.held_windows(&mut plan, now);
    Ok(Pass { plan, verdict: None, ended })
}

/// The first moment after `now` at which, with only the clock moving,
/// whether the standing plan holds on `input` could change; `g` is the
/// grid of `input` the pass worked on.
pub fn order_change(g: &Grid, standing: &Standing, input: &Input, now: i64, scratch: &mut OrderScratch) -> Option<i64> {
    g.next_order_change(input, standing, now, scratch)
}

/// A digest of every input that does not move with the clock: hours to
/// a renewal, to a pane's earliest switch and to its going back are left
/// out.
pub fn still(input: &Input) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let f = |x: f64| x.to_bits();
    for a in input.accounts {
        let q = &a.q;
        (q.id, f(q.r), f(q.f), q.open, q.stale, f(a.spare), a.price.map(f)).hash(&mut h);
    }
    for p in input.panes {
        (p.sid, p.on, p.restricted, p.speed.map(f), p.high.map(f), p.low.map(f), f(p.rewrite), f(p.lost_work), f(p.clean_per_h)).hash(&mut h);
        (p.long_background, p.left.map(|l| l.0), p.barred, p.switches_left, p.disturb_left, p.attended).hash(&mut h);
    }
    (input.young.map(f), f(input.window_full), f(input.pi), input.fleet_left, input.notices_left, input.stale_feed, input.limits.digest(), input.limits.profile).hash(&mut h);
    h.finish()
}
