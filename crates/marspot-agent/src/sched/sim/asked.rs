//! v5 asked about one pane beside the record: what it would do with the
//! pane at each reading, whatever the pane is doing, while the record's
//! own moves play and nothing is acted on.
//!
//! A pane's background work can hold back every move, and the move's
//! value is then on no record.  Each `sim.v5.pane` line gives v5's best
//! move for the pane with its value, or none where no account that takes
//! the pane would keep it for the day, then what the layout loses over
//! the week past the day before and after it (`strand_line`).

use super::super::obs;
use super::super::state::State;
use super::Driver;
use super::value_moves::V5_EVERY_S;
use crate::sched::level2::{Input, v5};

impl Driver {
    pub fn ask(&mut self, sid: Option<u64>) {
        self.mover.ask = sid;
    }

    pub(super) fn asked(&mut self, st: &State, now: i64, rewrite: &impl Fn(usize) -> f64) {
        let Some(sid) = self.mover.ask else { return };
        if st.ix(sid).is_none_or(|k| !st.panes[k].alive) || self.mover.at.is_some_and(|at| now - at < V5_EVERY_S) {
            return;
        }
        let Some(b) = obs::built(st, &mut self.seen, now, &self.limits, &self.planner.standing, rewrite) else { return };
        self.mover.at = Some(now);
        let input = obs::input(&b, self.limits);
        let fives = crate::sched::sim::five::plan(&self.seen.feed.fives, &self.seen.feed.quants, now);
        let sp = v5::Spread::of(self.seen.forecast.as_ref()).with_resets(self.mover.resets_per_day).with_fives(fives);
        let Some(p) = input.panes.iter().find(|p| p.sid == sid) else { return };
        let room = |id: u8| input.accounts.iter().find(|a| a.q.id == id).map_or_else(|| "-".into(), |a| format!("{:.3}/{:.3}/{:.1}", a.q.r, a.q.f, a.q.t));
        let m = v5::moves(&input, &sp, &[], |i| input.panes[i].sid == sid, |_, _| true).into_iter().next();
        let lost = strand_line(&input, &sp, m.as_ref());
        let what = m.map_or_else(|| "to=- worth=0".into(), |m| format!("to=P{} worth={} there={} {}", m.to, u8::from(m.worth()), room(m.to), m.line()));
        self.log.push((now, "sim.v5.pane", format!("on=P{} mean={:.5},{:.5} here={} {what} {lost}", p.on, p.mean[0], p.mean[1], room(p.on))));
    }
}

/// What the layout loses over the week past the day as it stands and
/// after `m`, points: `J` does not hold it, and no resting move is valued
/// by it (`v5::strand`).
fn strand_line(input: &Input, sp: &v5::Spread, m: Option<&v5::Move>) -> String {
    let on = v5::layout(input);
    let to: Vec<u8> = input.panes.iter().zip(&on).map(|(p, on)| m.filter(|m| m.sid == p.sid).map_or(*on, |m| m.to)).collect();
    let of = |on: &[u8]| {
        let w = v5::strand::week(input, sp, on);
        format!("stranded={:.5} lapsed={:.5} price={:.2}/{:.2} cost={:.5}", w.stranded, w.lapsed, w.price_f, w.price_w, w.cost())
    };
    format!("week_before[{}] week_after[{}]", of(&on), of(&to))
}
