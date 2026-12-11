//! What the replay's planner reads at a pass, assembled by the code the
//! shell assembles it with: the facts folded as they come and the
//! forecast built from them at the first pass of each hour
//! (`sched::forecast`), the class plan with its held price
//! (`drive::classes`), level 2's input from each pane's row
//! (`drive::input`).
//!
//! A pane's row carries its measured speed (three-hour half-life) as
//! the scan's rate; the forecast levels and bands it.  A switch costs
//! what this machine measured for the context the pane's last reply
//! read.  The records hold neither stored resets nor helpers, and they
//! start cold: the shell had fifteen days of facts behind it where the
//! replay has none before its first hour.

use super::super::loop_price::{self, MEASURED, Pricing};
use super::super::Limits;
use super::W;
use crate::quota::speed::Slope;
use crate::quota::{KAPPA_FABLE, Quant};
use crate::sched::drive::classes::Inputs;
use crate::sched::drive::input::{self, Built, Row, Scan};
use crate::sched::forecast::{self, HOUR};
use crate::sched::level1::Level1;

const PRICING: Pricing = Pricing::Context(MEASURED);
const DAY_S: i64 = 86_400;
/// A pane with the user at a boundary this recently is attended, seconds.
pub(super) const ATTENDED_S: i64 = 3600;
/// The window the Fable readings' slope is taken over, seconds.
const SLOPE_F_S: i64 = 6 * 3600;

impl W {
    pub(super) fn speeds(&self, sid: u64, now: i64) -> [f64; 2] {
        let p = &self.panes[&sid];
        let (f, n, _) = p.used.rate_or_default(now, p.class);
        [f, n]
    }

    /// The forecast as the shell has it at `now`: built at the first
    /// pass of each hour from the facts and the fleet's whole hours.
    fn forecast(&mut self, now: i64) {
        let hour = now.div_euclid(HOUR);
        if self.forecast_hour == Some(hour) {
            return;
        }
        self.forecast_hour = Some(hour);
        self.facts.prune(now);
        let first = self.hours.keys().next().copied().unwrap_or(hour * HOUR);
        let rows: Vec<_> = (first / HOUR..hour).map(|h| (h * HOUR, Some(self.hours.get(&(h * HOUR)).copied().unwrap_or([0.0; 2])))).collect();
        self.facts.set_hours(rows);
        let live: Vec<u64> = self.panes.keys().copied().collect();
        self.forecast = Some(forecast::build(&self.facts, now, &live));
    }

    /// Level 2's input at `now` under `lim` and the class plan it reads;
    /// `None` without an account.
    pub(super) fn read(&mut self, now: i64, lim: &Limits) -> Option<(Built, Level1)> {
        let quants: Vec<Quant> = self.accs.iter().map(|a| a.q.clone()).collect();
        for q in &quants {
            self.slopes.entry(q.id).or_default().note(now, 1.0 - q.f / KAPPA_FABLE, SLOPE_F_S);
        }
        self.slopes.retain(|id, _| quants.iter().any(|q| q.id == *id));
        self.forecast(now);
        let sids: Vec<u64> = self.panes.keys().copied().collect();
        let speeds: Vec<[f64; 2]> = sids.iter().map(|sid| self.speeds(*sid, now)).collect();
        let scan = [0, 1].map(|c| speeds.iter().map(|s| s[c]).sum());
        let slope_f = self.slopes.values().filter_map(Slope::rate).map(|r| r.max(0.0) * KAPPA_FABLE).sum();
        self.classes.step(now as u64, Inputs::new(quants, Vec::new(), scan, self.forecast.as_ref(), slope_f));
        let (ci, l1) = self.classes.last()?;
        let rows: Vec<Row> = sids
            .iter()
            .zip(&speeds)
            .map(|(sid, sp)| {
                let p = &self.panes[sid];
                let ctx = if p.ctx > 0 { p.ctx } else { loop_price::FIXED_CTX };
                Row {
                    sid: *sid,
                    on: p.on,
                    class: p.class,
                    rate: sp[0] + sp[1],
                    restricted: sp[0],
                    bound_at: p.moved_at.or(p.opened_at),
                    left: p.left,
                    moved: input::moved(p.planned.iter(), now),
                    rewrite: loop_price::cost(PRICING, p.class, ctx),
                    attended: p.user_at.is_some_and(|t| now - t < ATTENDED_S),
                }
            })
            .collect();
        // what the shell counts: every switch of the fleet in the last day
        let moved_today = self.out.moves.iter().filter(|m| now - m.0 < DAY_S).count();
        let scan = Scan { now, forecast: self.forecast.as_ref(), accounts: &ci.accounts, level1: l1, standing: &self.planner.standing, limits: lim, moved_today, stale_feed: false };
        Some((input::build(&scan, &rows), l1.clone()))
    }
}
