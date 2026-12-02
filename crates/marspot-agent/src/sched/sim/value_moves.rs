//! Moves made beside today's rule by a valuation: the one the shell
//! runs (`level2::value`: J's own switch charge, the panes on the wrong
//! kind of room) or v5 (`level2::v5`), carried out as the shell's main
//! thread carries them out: one at a time, a resting pane that has not
//! changed account within the dwell, the fleet's day not used up, told
//! a minute ahead.  Valued at most once a minute, as the shell does.

use super::super::obs;
use super::super::script::{ResetKind, Script};
use super::super::state::State;
use super::{Act, Driver, Kind};
use crate::sched::drive::clock;
use crate::sched::drive::today::Scene;
use crate::sched::level2::value::{self, DWELL_H};
use crate::sched::level2::v5;

/// At most this often, seconds.
const EVERY_S: i64 = 60;
/// v5's scenarios are logged at most this often (`Driver::probe`), seconds.
const PROBE_S: i64 = 1800;

#[derive(Debug, Default)]
pub struct Mover {
    at: Option<i64>,
    /// The move told and not yet made: pane, account.
    pub told: Option<(u64, u8)>,
    /// Log v5's scenarios every half hour (`Config::probe`), and when last.
    probe: bool,
    probed: Option<i64>,
    /// The world's resets a day, `[full, window]`: its rate, never its
    /// moments (v5 counts the room they bring).
    resets_per_day: [f64; 2],
}

impl Mover {
    pub fn new(s: &Script) -> Mover {
        let days = (s.end as f64 / 86_400.0).max(1.0);
        let n = |k: ResetKind| s.resets.iter().filter(|r| r.kind == k).count() as f64 / days;
        Mover { resets_per_day: [n(ResetKind::Full), n(ResetKind::Window)], ..Mover::default() }
    }
}

impl Driver {
    pub fn probe(&mut self, on: bool) {
        self.mover.probe = on;
    }

    /// The best move worth making that nothing holds back, noticed.
    pub(super) fn value_moves(&mut self, st: &State, now: i64, rewrite: &impl Fn(usize) -> f64, scene: &Scene, acts: &mut Vec<Act>) {
        // a told pane moved or gone before its minute was up
        if self.mover.told.is_some_and(|(sid, _)| st.ix(sid).is_none_or(|k| st.panes[k].notice.is_none())) {
            self.mover.told = None;
        }
        if self.mover.told.is_some() || self.mover.at.is_some_and(|at| now - at < EVERY_S) {
            return;
        }
        let day = st.day_moves.iter().filter(|at| clock::within(now, **at, clock::DAY_S)).count();
        if day >= self.limits.fleet_per_day {
            return;
        }
        let free = |sid: u64| {
            let Some(k) = st.ix(sid) else { return false };
            let p = &st.panes[k];
            let changed = p.left.is_some_and(|(_, at)| ((now - at) as f64) < DWELL_H * 3600.0);
            p.alive && p.resting && p.turn.is_none() && !p.blocked && p.notice.is_none() && !p.helper && !changed && !acts.iter().any(|a| matches!(a, Act::Move(m, ..) if *m == k))
        };
        let Some(b) = obs::built(st, &mut self.seen, now, &self.limits, &self.planner.standing, rewrite) else { return };
        let input = obs::input(&b, self.limits);
        let sp = v5::Spread::of(self.seen.forecast.as_ref()).with_resets(self.mover.resets_per_day);
        if self.mover.probe && self.mover.probed.is_none_or(|at| now - at >= PROBE_S) {
            self.mover.probed = Some(now);
            self.log.push((now, "sim.v5.eval", eval_line(&input, &sp)));
        }
        if !input.panes.iter().any(|p| free(p.sid)) {
            return;
        }
        self.mover.at = Some(now);
        let best = match self.kind {
            Kind::V5 => {
                // a helper is counted where it runs and never moved
                let m = v5::moves(&input, &sp, &[], |i| free(input.panes[i].sid), |i, to| today_keeps(scene, input.panes[i].sid, to, now));
                m.into_iter().find(|m| m.worth()).map(|m| (m.sid, m.to, m.line()))
            }
            _ => {
                let all = value::best(&input, &value::flagged(&input));
                all.into_iter().find(|v| v.value > 0.0 && free(v.sid)).map(|v| (v.sid, v.to, v.line()))
            }
        };
        let Some((sid, to, line)) = best else { return };
        let Some(k) = st.ix(sid) else { return };
        self.log.push((now, "sim.value", line));
        self.mover.told = Some((sid, to));
        acts.push(Act::Notice(k, to));
    }
}

/// Whether today's rule, deciding about pane `sid` once it rests on `to`
/// (moved there from where it is now, no longer cooling down from the
/// move), leaves it there.
fn today_keeps(scene: &Scene, sid: u64, to: u8, now: i64) -> bool {
    let Some(j) = scene.panes.iter().position(|p| p.sid == sid) else { return true };
    let mut s = scene.clone();
    let from = s.panes[j].profile;
    s.table[j].0 = Some(to);
    let p = &mut s.panes[j];
    (p.profile, p.bound_at, p.left, p.resting, p.out) = (to, None, Some((from, now)), true, false);
    s.desk = None;
    s.band_last_hour = 0;
    !s.decide(j, 0).to.is_some_and(|(t, why)| why.resting() && t != to)
}

/// v5's scenarios of the layout as it stands: the young demand, and per
/// scenario (Fable band, other band) the demand over the horizon, what
/// is served, the panes refused and what leaving costs them, weeks.
fn eval_line(input: &crate::sched::level2::Input, sp: &v5::Spread) -> String {
    let band = |b: usize| ["level", "high", "low"][b.min(2)];
    let sum = |f: &dyn Fn(&crate::sched::level2::Pane) -> [f64; 2]| input.panes.iter().fold([0.0; 2], |a, p| [a[0] + f(p)[0], a[1] + f(p)[1]]);
    let (lv, hi) = (sum(&|p| p.mean), sum(&|p| p.high));
    let mut s = format!("young={:.5},{:.5} panes={} level={:.5},{:.5} high={:.5},{:.5} spread={:.2},{:.2}/{:.2},{:.2} resets={:.2},{:.2}", input.young[0], input.young[1], input.panes.len(), lv[0], lv[1], hi[0], hi[1], sp.lo[0], sp.hi[0], sp.lo[1], sp.hi[1], sp.resets[0], sp.resets[1]);
    for a in input.accounts {
        let q = &a.q;
        s.push_str(&format!(" acct={}:r={:.3},f={:.3},t={:.1},tf={:.1},open={}", q.id, q.r, q.f, q.t, q.tf, q.open));
    }
    for x in v5::each(input, sp, &v5::layout(input), &[]) {
        s.push_str(&format!(" {}/{}:w={:.2},d={:.5},s={:.5},r={},x={:.5}", band(x.bands.fable), band(x.bands.plain), x.w, x.demand, x.served, x.refused, x.exit));
    }
    s
}
