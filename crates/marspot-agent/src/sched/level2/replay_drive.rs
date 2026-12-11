//! The replay's planner as the shell drives it: each pass on the input
//! the shell's own code assembles (`replay_input`), the switches it
//! hands over decided by the shell's executor.
//!
//! Background work is not modelled: nothing is lost by a switch, and
//! what a switch rewrites is not drawn from the account it lands on.

use crate::sched::drive::notices::{holds, until};
use crate::sched::drive::{self, Obs, planner};
use super::super::exec::boundary::CLEAN_S;
use super::super::exec::{self, At, Watched, Would};
use super::fx::Bound;
use super::input::ATTENDED_S;
use super::super::route::{Newcomer, RefusedTo, Routing};
use super::super::{H2, Input, Kind, Limits};
use super::{Look, Mode, W, Watch};
use crate::quota::choose::{MUST_LAST_H, Mover};
use crate::quota::replay::Kind as Decision;
use crate::quota::waste::{self, PARAMS};
use crate::quota::{Class, KAPPA_FABLE, Load, RHO0};
use crate::sched::forecast::Boundary;

const DAY_S: i64 = 86_400;

fn high_of(class: Class) -> f64 {
    if class == Class::Restricted { 2.5 } else { 1.5 }
}

impl W {
    /// One pass at `now`, as the shell's scan runs it: the input read,
    /// the speeds calibrated, a full search when a trigger is due, else
    /// the standing plan re-timed; the routing table and the watched
    /// switches from what it leaves.
    pub(super) fn pass(&mut self, now: i64, lim: Limits) {
        let Some((mut b, l1)) = self.read(now, &lim) else {
            self.watch.clear();
            self.planner.deadlines.passed();
            return;
        };
        for (a, s) in self.accs.iter_mut().zip(&l1.spare) {
            a.spare = *s;
        }
        let quants: Vec<_> = b.accounts.iter().map(|x| x.q.clone()).collect();
        let asked: Vec<f64> = quants.iter().map(|q| b.panes.iter().filter(|p| p.on == q.id).map(|p| p.speed[0] + p.speed[1]).sum()).collect();
        let (f, _) = self.planner.calibrate(now, &quants, &asked, b.stale_feed);
        planner::scale(&mut b.panes, f);
        let input = Input { accounts: &b.accounts, panes: &b.panes, young: b.young, window_full: KAPPA_FABLE, pi: b.pi, fleet_left: b.fleet_left, notices_left: lim.notices_per_hour, stale_feed: b.stale_feed, limits: lim };
        self.waits = super::super::guard::waits(&input);
        // the pass as the shell's planner runs it: told switches and windows about to open are held
        let told: Vec<(u64, u8, i64)> = self.panes.iter().filter_map(|(sid, p)| p.noticed.map(|(at, to)| (*sid, to, until(at)))).collect();
        let held: Vec<drive::Watch> = self.watch.iter().map(|w| drive::Watch { sid: w.sid, from: w.from, to: w.to, w: w.w }).collect();
        self.planner.hold(&holds(told, &held, now));
        self.out.passes += 1;
        let ran = self.planner.pass(&Obs { now, input: &input, refused: self.refused, offers: 0, outside: &b.outside, digest: Some(now as u64), today: None });
        self.refused = false;
        self.out.full += usize::from(ran.due.is_some());
        let Some(r) = &ran.done else {
            self.watch.clear();
            self.planner.deadlines.passed();
            return;
        };
        for (sid, why) in &r.ended.cancelled {
            self.out.churn.entry(*sid).or_default()[if *why == "gain gone" { 5 } else { 6 }] += 1;
        }
        let watch = self.planner.watch(&ran, &input, now, &mut Vec::new());
        // a soft day lets counted switches run past the fleet's day by design
        let counted = r.plan.switches.iter().filter(|s| s.order == 0 && !s.exempt).count();
        // today's rule hands no plan over: its shadow passes are not counted
        self.out.over_quota += usize::from(matches!(self.mode, Mode::Planner(_)) && lim.past_day == 0.0 && counted > input.fleet_left);
        let watch: Vec<Watch> = watch.into_iter().map(|w| Watch { sid: w.sid, from: w.from, to: w.to, w: w.w }).collect();
        self.churn(&watch);
        self.watch = watch;
        let table = Routing::of(&input, &r.plan);
        self.table = Some(match l1.scen.as_ref().filter(|_| self.priced) {
            Some(scen) => table.priced(&scen.now_price, &scen.price),
            None => table,
        });
    }

    /// How the watched switches moved from the last pass's to `new`, by
    /// pane: passes watched, re-targeted, dropped, deadline put later
    /// for the same target, and a notice left for a target no longer watched.
    fn churn(&mut self, new: &[Watch]) {
        for o in &self.watch {
            let c = self.out.churn.entry(o.sid).or_default();
            match new.iter().find(|n| n.sid == o.sid && n.from == o.from) {
                None => c[2] += 1,
                Some(n) if n.to != o.to => c[1] += 1,
                Some(n) => c[3] += usize::from(n.w.dead_at > o.w.dead_at),
            }
        }
        for n in new {
            let c = self.out.churn.entry(n.sid).or_default();
            c[0] += 1;
            let left = self.panes.get(&n.sid).and_then(|p| p.noticed).is_some_and(|x| x.1 != n.to);
            c[4] += usize::from(left);
        }
    }

    /// The shell's executor at `at` on every watched switch whose
    /// window is open: the live decision, with the ladder at the step
    /// that switches unattended panes.  A pane with the user at it is
    /// neither told nor switched, and one already told is told the switch
    /// is off; a pane not yet told is not told once the day's counted
    /// switches are made, unless its switch is exempt, which the day
    /// neither counts nor holds.  The records hold no keystrokes: nobody
    /// types at a deadline.
    pub(super) fn execute(&mut self, at: i64, lim: &Limits) {
        for w in self.watch.clone() {
            let k = self.out.looks.len();
            self.out.looks.push(Look { pass: self.out.passes, at, sid: w.sid, from: w.from, to: w.to, exempt: w.w.exempt, ..Look::default() });
            let Some(p) = self.panes.get_mut(&w.sid).filter(|p| p.on == w.from && !p.stalled) else { continue };
            if w.w.open_at > at {
                continue;
            }
            let told = p.noticed.filter(|n| n.1 == w.to);
            if p.user_at.is_some_and(|t| at - t < ATTENDED_S) {
                p.noticed = None;
                continue;
            }
            self.out.looks[k].act = true;
            let others = self.panes.iter().filter(|(sid, p)| **sid != w.sid && p.noticed.is_some() && !p.noticed_exempt).count();
            let today = self.out.planned.iter().filter(|x| at - x.0 < DAY_S && !x.5).count() + others;
            if told.is_none() && !w.w.exempt && today >= lim.fleet_per_day {
                self.out.looks[k].capped = true;
                continue;
            }
            let watched = Watched { noticed_at: told.map(|n| n.0), ..w.w };
            let would = exec::decide(&watched, &At { at, typed_at: None });
            self.out.diag[match would { Would::Wait => 0, Would::Notify => 1, Would::Switch => 2 }] += 1;
            match would {
                Would::Switch if self.open(w.to) => {
                    self.out.looks[k].made = true;
                    self.switch(at, w.sid, w.to, Some((Kind::Notice, w.w.exempt)));
                }
                Would::Notify => {
                    let p = self.panes.get_mut(&w.sid).expect("the pane");
                    (p.noticed, p.noticed_exempt) = (Some((at, w.to)), w.w.exempt);
                    self.out.notices += 1;
                }
                _ => {}
            }
        }
    }

    /// A recorded boundary of `sid` at `at`: what the shell reads of it.
    pub(super) fn at_boundary(&mut self, at: i64, sid: u64, b: Bound) {
        let Some(p) = self.panes.get_mut(&sid) else { return };
        if b.ctx > 0 {
            p.ctx = b.ctx;
        }
        let clean = !b.live && b.quiet >= CLEAN_S;
        self.facts.boundary(sid, Boundary { at, clean, tasks: u32::from(b.live), oldest_s: None });
        if b.user {
            p.user_at = Some(at);
        }
    }

    /// The account a new pane appears on now, as the shell has it: it
    /// stays on the account it opened on, `recorded`, while that is open
    /// here, else goes where today's rule puts it on the replay's own
    /// accounts.  The routing table books it as the shell's shadow
    /// placement does, which moves no pane.
    pub(super) fn place_new(&mut self, now: i64, class: Class, recorded: u8) -> u8 {
        let to = if self.open(recorded) {
            recorded
        } else {
            let mover = Mover { class, rate: RHO0, tokens: None, fable: None };
            self.today(now, None, mover, 0, &Decision::New { horizon_h: MUST_LAST_H }).unwrap_or(recorded)
        };
        if let Some(t) = self.table.as_mut() {
            let m = Newcomer { class, rate: RHO0, high: RHO0 * high_of(class), life_h: H2, share: None };
            t.place_or(&m, None, Some(to));
        }
        to
    }

    /// Where a refused pane goes: the routing table's entry, else today's
    /// objective, which is also the table's pick when it is short.
    pub(super) fn place_refused(&mut self, now: i64, sid: u64) -> Option<u8> {
        let sp = self.speeds(sid, now);
        let p = &self.panes[&sid];
        let (on, class) = (p.on, p.class);
        let rate = if sp[0] + sp[1] > 0.0 { sp[0] + sp[1] } else { RHO0 };
        let share = (sp[0] + sp[1] > 0.0).then(|| sp[0] / (sp[0] + sp[1]));
        let m = Newcomer { class, rate, high: rate * high_of(class), life_h: H2, share };
        let today = self.today_out(now, sid, rate, sp[0]);
        if let Some(to) = self.table.as_mut().filter(|_| self.priced).and_then(|t| t.priced_pick(&m, Some(on)).and_then(|to| t.take(to, &m))) {
            return self.open(to.to).then_some(to.to);
        }
        match self.table.as_mut().map(|t| t.place_refused(&m, on, sid, today)) {
            Some(RefusedTo::To(x)) if self.open(x.to) => Some(x.to),
            _ => today,
        }
    }

    /// Today's rule's account for refused pane `sid`.
    fn today_out(&self, now: i64, sid: u64, rate: f64, fable: f64) -> Option<u8> {
        let p = &self.panes[&sid];
        let mover = Mover { class: p.class, rate, tokens: Some(p.ctx), fable: Some(fable) };
        self.today(now, Some(sid), mover, p.on, &Decision::Out { horizon_h: MUST_LAST_H })
    }

    /// Today's rule's account for `mover` on the replay's accounts, the
    /// panes but `skip` loading them.
    fn today(&self, now: i64, skip: Option<u64>, mover: Mover, here: u8, kind: &Decision) -> Option<u8> {
        let q: Vec<_> = self.accs.iter().map(|a| a.q.clone()).collect();
        let mut loads = vec![Load::default(); q.len()];
        for (s, x) in self.panes.iter().filter(|(s, _)| Some(**s) != skip) {
            let v = self.speeds(*s, now);
            if let Some(j) = q.iter().position(|a| a.id == x.on) {
                loads[j].restricted += v[0];
                loads[j].plain += v[1];
            }
        }
        waste::decide(&q, &loads, mover, here, Some(KAPPA_FABLE), kind, 0, &PARAMS).map(|(t, _)| t)
    }
}
