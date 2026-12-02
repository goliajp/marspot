//! v5 in place of today's rule's resting moves: the rule still finds a
//! refused pane a way out (the pane cannot stay) and still moves a pane
//! off an account that will refuse it soon (leave early), but the
//! account it goes to is v5's, and every other move made at a rest
//! (the rule's waste moves among them) is v5's own (`value_moves`).
//!
//! Run as one more mover beside today's rule, v5's moves replaced none
//! of the rule's: the rule kept making its own resting moves (waste,
//! leave early), each v5 move was one more switch, and a pane v5 put
//! somewhere the rule ranked lower was moved again later.  Simulated
//! over four worlds and four seeds that way, v5 switched more than
//! today's rule in nearly every cell.  With the rule's leave-early
//! moves dropped as well, v5 let more Fable room lapse in the
//! oversubscribed worlds than the rule did.
//!
//! A moved pane's target: among the accounts that take it, have not
//! refused it and hold it at the level for the day, those whose `J` is
//! no worse than the rule's target's; of them the one that loses least
//! over the week past the day (`v5::strand`: Fable room other work
//! strands, room that lapses), when that is `WEEK_MIN` less than the
//! rule's target; then the one renewing first.

use super::super::obs;
use super::super::state::State;
use super::Driver;
use crate::quota::replay::Why;
use crate::sched::level2::v5::{self, Spread};
use crate::sched::level2::{Input, TIE};

/// A target must lose this much less over the week, weeks (a point):
/// below it the two are the same within the speeds' error.
const WEEK_MIN: f64 = 0.01;

impl Driver {
    /// Today's rule's `moves` (pane, account, why): all but its way-out
    /// and leave-early moves dropped, each kept one sent where v5 says.
    pub(super) fn v5_targets(&mut self, st: &State, now: i64, rewrite: &impl Fn(usize) -> f64, moves: &mut Vec<(u64, u8, Why)>) {
        moves.retain(|m| matches!(m.2, Why::Out | Why::LeaveEarly));
        if moves.is_empty() {
            return;
        }
        let Some(b) = obs::built(st, &mut self.seen, now, &self.limits, &self.planner.standing, rewrite) else { return };
        let input = obs::input(&b, self.limits);
        let sp = Spread::of(self.seen.forecast.as_ref()).with_resets(self.mover.resets_per_day);
        let mut on = v5::layout(&input);
        for m in moves.iter_mut() {
            let Some(i) = input.panes.iter().position(|p| p.sid == m.0) else { continue };
            if let Some((to, line)) = best(&input, &sp, &on, i, m.1) {
                self.log.push((now, "sim.v5.target", format!("sid={} rule=P{} v5=P{to} {line}", m.0, m.1)));
                m.1 = to;
            }
            on[i] = m.1;
        }
    }
}

/// v5's target for pane `i` the rule sends to `rule`, when it differs.
fn best(input: &Input, sp: &Spread, on: &[u8], i: usize, rule: u8) -> Option<(u8, String)> {
    let p = &input.panes[i];
    let at = |id: u8| {
        let mut to = on.to_vec();
        to[i] = id;
        (v5::holds(input, sp, &to, &[], i), v5::j(input, sp, &to, &[]).total, v5::strand::week(input, sp, &to).cost())
    };
    let (_, j_rule, w_rule) = at(rule);
    let cands: Vec<(usize, u8, f64, f64)> = (0..input.accounts.len())
        .filter_map(|k| {
            let id = input.accounts[k].q.id;
            let ok = id != p.on && id != rule && p.barred & (1u64 << (id % 64)) == 0 && v5::takes(input, k, p.restricted);
            ok.then(|| at(id)).filter(|x| x.0 && x.1 <= j_rule + TIE).map(|x| (k, id, x.1, x.2))
        })
        .collect();
    let least = cands.iter().map(|c| c.3).fold(f64::INFINITY, f64::min);
    if least > w_rule - WEEK_MIN {
        return None;
    }
    let t = |k: usize| input.accounts[k].q.t;
    let c = cands.into_iter().filter(|c| c.3 <= least + TIE).min_by(|a, b| t(a.0).total_cmp(&t(b.0)).then(a.1.cmp(&b.1)))?;
    Some((c.1, format!("j_rule={j_rule:.5} week_rule={w_rule:.5} j_v5={:.5} week_v5={:.5}", c.2, c.3)))
}
