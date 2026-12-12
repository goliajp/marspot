//! A plan as a commitment across passes.
//!
//! The structure of a plan is which pane goes to which account, in what
//! order; the timing is the windows.  Timing is worked out again with
//! no inertia at every full search and every pass whose inputs changed
//! other than by the clock; a pass on inputs only the clock moved keeps
//! the windows.  A new structure replaces the standing
//! one only when its money is lower by more than `max(0.05 points, 25%
//! of the switch's gain)` summed over the switches it changes, or it
//! costs no more and saves a quarter of a stall hour (the selector's own
//! rule between money and efficiency), or it moves fewer panes onto an
//! account that then refuses them for the restricted window, net of the
//! refusals it averts against doing nothing (`Totals::excess`), or when
//! the standing one no longer holds (a pane gone or moved, a target that
//! fails a filter).
//!
//! A switch whose window is open is committed: it is not re-targeted
//! for a better score, only cancelled when its target fails a filter or
//! its gain is gone: worked out again, it no longer saves money, nor
//! costs no more and saves a quarter of a stall hour (the rule every
//! plan is held to against doing nothing).  A window whose deadline
//! passes with the pane where it was is a miss.  After a miss or a
//! cancel the pane is pinned to its account for an hour.
//!
//! Plan ids chain: each is a hash of the previous id, a digest of the
//! inputs and the structure, so a replay from the first plan fact
//! gives the same ids.

use super::gone::{gone, renewed};
use super::grid::Grid;
use super::{Input, MIN_GAIN, MIN_GAIN_EFF, Plan, Sched};

/// A pin after a miss or a cancel, seconds.
pub const PIN_S: i64 = 3600;
/// Share of a switch's gain a change of structure must beat.
pub const INERTIA: f64 = 0.25;
/// Pins kept at most.
const PINS_CAP: usize = 64;
const SWITCHES_CAP: usize = 128;
/// Windows are kept to the second: a window opening at a cut may read
/// up to half a second after it.
const SECOND_H: f64 = 1.0 / 3600.0;
/// Float noise in a sum of cut times, hours.
const DWELL_EPS_H: f64 = 1e-9;

/// One switch of the standing plan, in absolute time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Planned {
    pub sid: u64,
    pub from: u8,
    pub to: u8,
    pub order: u8,
    pub open_at: i64,
    pub dead_at: i64,
    pub gain: f64,
    pub gain_eff: f64,
    /// A first switch the search placed on its target's renewal.
    pub on_renewal: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Standing {
    pub id: u64,
    pub switches: Vec<Planned>,
    pins: Vec<(u64, i64)>,
    /// The share of a switch's gain a change of structure must beat;
    /// `INERTIA` unless the profile says otherwise.
    pub inertia: Option<f64>,
    /// The still inputs (`pass::still`) the windows were last placed on.
    pub anchored: Option<u64>,
    /// Each window opens this late (the replay's lateness of the shell's scan).
    #[cfg(test)]
    pub delay: Option<super::standing_delay::Delay>,
}

/// What a pass did with the structure.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// The new structure was adopted; the switches it changed.
    Adopted { changed: usize },
    /// The standing one was kept: its money and the candidate's.
    Kept { standing: f64, candidate: f64, panes: Vec<u64> },
}

/// What happened to committed switches this pass.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ended {
    pub cancelled: Vec<(u64, &'static str)>,
    pub missed: Vec<u64>,
}

fn fnv(h: u64, x: u64) -> u64 {
    let mut h = h;
    for b in x.to_le_bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The id of a plan with `structure` after `prev`, on inputs `digest`.
pub fn plan_id(prev: u64, digest: u64, structure: &[(u64, u8, u8)]) -> u64 {
    let mut h = fnv(fnv(0xcbf2_9ce4_8422_2325, prev), digest);
    for &(sid, to, order) in structure {
        h = fnv(fnv(h, sid), u64::from(to) << 8 | u64::from(order));
    }
    h
}

/// `(sid, to, order)` of every switch, sorted.
pub fn structure_of(plan: &Plan) -> Vec<(u64, u8, u8)> {
    let mut v: Vec<(u64, u8, u8)> = plan.switches.iter().map(|s| (s.sid, s.to, s.order)).collect();
    marspot_sort::all(&mut v);
    v
}

impl Standing {
    /// Hours pane `sid` stays pinned from `now`.
    pub fn pinned_h(&self, sid: u64, now: i64) -> Option<f64> {
        self.pins.iter().find(|p| p.0 == sid && p.1 > now).map(|p| (p.1 - now) as f64 / 3600.0)
    }

    pub fn pin(&mut self, sid: u64, now: i64) {
        self.pins.retain(|p| p.0 != sid && p.1 > now);
        if self.pins.len() < PINS_CAP {
            self.pins.push((sid, now + PIN_S));
        }
    }

    /// The first switch of pane `sid` to `to` is not missed before
    /// `until`: the executor told its session of it, and the switch comes
    /// a fixed time after that notice whatever the window said.  Every
    /// pass works the windows out again, so the executor says it again
    /// after each pass.
    pub fn hold_until(&mut self, sid: u64, to: u8, until: i64) {
        for s in self.switches.iter_mut().filter(|s| s.sid == sid && s.to == to && s.order == 0) {
            s.dead_at = s.dead_at.max(until);
        }
    }

    pub fn committed(&self, now: i64) -> impl Iterator<Item = &Planned> {
        self.switches.iter().filter(move |s| s.open_at <= now)
    }

    /// The standing schedules on `input`'s panes, re-timed to `now`;
    /// `None` when a switch no longer holds.
    pub fn schedules(&self, input: &Input, g: &Grid, now: i64) -> Option<Vec<Sched>> {
        let mut out = vec![Sched::STAY; input.panes.len()];
        let mut sw = self.switches.clone();
        marspot_sort::by_key(&mut sw, |s| (s.sid, s.order));
        for s in &sw {
            let p = input.panes.iter().position(|x| x.sid == s.sid)?;
            let j = input.accounts.iter().position(|a| a.q.id == s.to)?;
            let open_h = ((s.open_at - now) as f64 / 3600.0).max(0.0);
            let at = if s.order == 0 {
                if input.panes[p].on != s.from {
                    return None;
                }
                let at = g.cuts.iter().position(|c| *c >= open_h - SECOND_H).unwrap_or(0).max(g.first[p]);
                let (now_in, after) = (g.admits(input, p, j), g.admits_after_renewal(input, p, j));
                // a return the search placed on its target's renewal is
                // admitted from there.  Its window opens at the renewal when
                // the target did not take the pane at planning; one planned
                // while the target still took it opens a lead before the
                // source's deadline, and if the target has stopped taking the
                // pane since, it falls on the renewal's cut: mapped to the cut
                // its window opens at, it would not hold a second after the
                // search and every pass would search again.  A switch placed
                // earlier whose target stopped taking the pane since is not
                // put off to the renewal: it no longer holds, and a search
                // may find a target now.  Past the target's renewal with no
                // reading since, the grid knows no renewal there: the return
                // holds where it stands until a reading comes
                let at = match g.renews[j] {
                    Some(r) if s.on_renewal && r > at && !now_in && after => r,
                    _ => at,
                };
                let passed = s.on_renewal && after && input.accounts[j].renewed;
                if !(now_in || passed || (after && g.renews[j].is_some_and(|r| at >= r))) {
                    return None;
                }
                at
            } else {
                // the rounding tolerance is for the stored window only:
                // the dwell after the first switch is exact
                let dwell = g.cuts[out[p].hops().first()?.at as usize] + input.limits.dwell_h;
                g.cuts.iter().position(|c| *c >= open_h - SECOND_H && *c >= dwell - DWELL_EPS_H)?
            };
            if at >= g.segs() || out[p].n as usize != s.order as usize {
                return None;
            }
            out[p].push(j, at);
        }
        (0..out.len()).all(|p| g.in_time(p, &out[p])).then_some(out)
    }

    /// Committed switches whose gain is gone or whose deadline passed are
    /// ended; their panes are pinned.  `timed` is the standing plan
    /// worked out on this pass's inputs.
    pub fn end(&mut self, timed: Option<&Plan>, input: &Input, now: i64) -> Ended {
        let mut ended = Ended::default();
        let mut keep = Vec::with_capacity(self.switches.len());
        for s in self.switches.clone() {
            let on = input.panes.iter().find(|p| p.sid == s.sid).map(|p| p.on);
            let gain = timed.and_then(|t| t.switches.iter().find(|x| x.sid == s.sid && x.order == s.order)).map(|x| (x.gain, x.gain_eff, x.exempt));
            let why = if s.open_at > now || s.order > 0 {
                None
            } else if on.is_none() || on == Some(s.to) {
                Some("done or gone")
            } else if s.dead_at <= now {
                ended.missed.push(s.sid);
                Some("missed")
            } else if timed.is_none() {
                Some("target fails a filter")
            // one that averts a refusal soon stays while it costs no money
            // and saves any stall: the refusal pays the same rewrite, so the
            // refusal's stall is all it saves, and a keeper's switch at its
            // account's latest moment saves no more than that.  A switch onto
            // an account renewed with no reading since is not judged by a
            // gain worked out on the reading from before the renewal
            } else if !renewed(input, s.to) && gain.is_none_or(|(g, eff, averts)| gone(g, eff, averts)) {
                Some("gain gone")
            } else {
                None
            };
            match why {
                Some("done or gone") => {}
                Some("missed") => self.pin(s.sid, now),
                Some(w) => {
                    ended.cancelled.push((s.sid, w));
                    self.pin(s.sid, now);
                }
                None => keep.push(s),
            }
        }
        let gone: Vec<u64> = ended.cancelled.iter().map(|c| c.0).chain(ended.missed.iter().copied()).collect();
        keep.retain(|s| !gone.contains(&s.sid));
        self.switches = keep;
        ended
    }

    /// Weighs `candidate` (a full search) against the standing plan as
    /// worked out on the same inputs, `timed`; adopts it or keeps the
    /// standing structure re-timed.  `averts`: the candidate refuses
    /// fewer panes than `timed` on the terms a search takes a plan for
    /// that alone (`averts::averts`).
    pub fn weigh(&mut self, candidate: &Plan, timed: Option<&Plan>, averts: bool, digest: u64, now: i64) -> Verdict {
        let new = structure_of(candidate);
        let Some(timed) = timed else {
            return self.adopt(candidate, &new, digest, now);
        };
        let old = structure_of(timed);
        let changed: Vec<&(u64, u8, u8)> = new.iter().filter(|x| !old.contains(x)).chain(old.iter().filter(|x| !new.contains(x))).collect();
        if changed.is_empty() {
            self.retime(timed, now);
            return Verdict::Adopted { changed: 0 };
        }
        let gain_of = |x: &(u64, u8, u8)| candidate.switches.iter().chain(&timed.switches).find(|s| (s.sid, s.to, s.order) == *x).map_or(0.0, |s| s.gain);
        let bar: f64 = changed.iter().map(|x| MIN_GAIN.max(self.inertia.unwrap_or(INERTIA) * gain_of(x))).sum();
        let (c, t) = (&candidate.totals, &timed.totals);
        if c.money < t.money - bar || (c.money <= t.money + 1e-9 && c.eff <= t.eff - MIN_GAIN_EFF) || averts || c.excess(candidate.idle.refusals) < t.excess(timed.idle.refusals) {
            return self.adopt(candidate, &new, digest, now);
        }
        self.retime(timed, now);
        let mut panes: Vec<u64> = changed.iter().map(|x| x.0).collect();
        panes.dedup();
        Verdict::Kept { standing: timed.totals.money, candidate: candidate.totals.money, panes }
    }

    fn adopt(&mut self, plan: &Plan, structure: &[(u64, u8, u8)], digest: u64, now: i64) -> Verdict {
        // a search after the standing windows stopped holding can find the
        // standing structure again: new windows, the same plan and id
        let mut held: Vec<(u64, u8, u8)> = self.switches.iter().map(|s| (s.sid, s.to, s.order)).collect();
        marspot_sort::all(&mut held);
        if !held.is_empty() && held == structure {
            self.retime(plan, now);
            return Verdict::Adopted { changed: 0 };
        }
        let changed = structure.len().max(self.switches.len());
        self.id = plan_id(self.id, digest, structure);
        self.retime(plan, now);
        Verdict::Adopted { changed }
    }

    /// The gains of `plan`, the standing structure re-timed, with the
    /// windows kept as they stand.
    pub fn carry(&mut self, plan: &Plan) {
        for s in &mut self.switches {
            if let Some(x) = plan.switches.iter().find(|x| (x.sid, x.order) == (s.sid, s.order)) {
                (s.gain, s.gain_eff) = (x.gain, x.gain_eff);
            }
        }
    }

    /// The windows of `plan`, in absolute time.  A keeper's switch
    /// (`Switch::late`) that stood before opens no later than it stood: its
    /// latest moment is worked out at the high band, and while the panes run
    /// below it the moment worked out again moves on with the clock, so a
    /// window re-timed from each pass would never open.  The window it is
    /// held to is whichever stood under the same pane, accounts and order,
    /// however that one was placed: a switch first placed from the pane's
    /// earliest moment and placed as a keeper's on a later pass keeps the
    /// earlier window.
    pub fn retime(&mut self, plan: &Plan, now: i64) {
        let at = |h: f64| now + (h * 3600.0).round() as i64;
        #[cfg(test)]
        let delay = self.delay;
        let old = std::mem::take(&mut self.switches);
        self.switches = plan
            .switches
            .iter()
            .take(SWITCHES_CAP)
            .map(|s| {
                let fresh = at(s.t_open);
                #[cfg(test)]
                let fresh = fresh + delay.map_or(0, |d| d.late(s.sid, s.from, s.to, s.t_open, s.t_dead));
                let stood = old.iter().find(|o| (o.sid, o.from, o.to, o.order) == (s.sid, s.from, s.to, s.order)).filter(|_| s.late);
                let open_at = stood.map_or(fresh, |o| o.open_at.min(fresh));
                Planned { sid: s.sid, from: s.from, to: s.to, order: s.order, open_at, dead_at: at(s.t_dead), gain: s.gain, gain_eff: s.gain_eff, on_renewal: s.on_renewal }
            })
            .collect();
    }

    /// `plan`'s windows opened as late as `retime` opens the standing ones.
    #[cfg(test)]
    pub fn delay_plan(&self, mut plan: Plan) -> Plan {
        if let Some(d) = self.delay {
            for s in &mut plan.switches {
                s.t_open += d.late(s.sid, s.from, s.to, s.t_open, s.t_dead) as f64 / 3600.0;
            }
        }
        plan
    }

    /// `plan`'s keeper switches open where the standing plan holds them.
    pub fn held_windows(&self, plan: &mut Plan, now: i64) {
        for s in plan.switches.iter_mut().filter(|s| s.late) {
            if let Some(o) = self.switches.iter().find(|o| (o.sid, o.from, o.to, o.order) == (s.sid, s.from, s.to, s.order)) {
                s.t_open = s.t_open.min(((o.open_at - now) as f64 / 3600.0).max(0.0));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{acct, input, pane};
    use super::super::{Limits, exec, pass, plan};
    use super::*;

    #[test]
    fn sched_level2_a_told_switch_is_not_missed_before_the_notice_runs_out() {
        let mut a = [acct(1, 0.4, 0.4, 100.0), acct(2, 0.6, 0.0, 120.0)];
        a[0].spare = 0.0;
        let p = [pane(10, 1, false, 0.0, 0.004)];
        let mut st = Standing::default();
        pass::full(&mut st, &input(&a, &p), 1, 1000);
        let to = st.committed(1000).next().expect("committed").to;
        // a window that closes as it opens
        st.switches[0].dead_at = st.switches[0].open_at;
        let mut untold = st.clone();
        st.hold_until(10, to, 1000 + exec::NOTICE_S + exec::TYPED_MAX_S);
        let at = 1000 + exec::NOTICE_S;
        assert!(pass::retime(&mut untold, &input(&a, &p), at).is_some_and(|r| r.ended.missed == vec![10]));
        let r = pass::retime(&mut st, &input(&a, &p), at).expect("the structure holds");
        assert!(r.ended.missed.is_empty() && r.plan.switches.iter().any(|s| s.sid == 10 && s.to == to), "{:?}", r.ended);
    }

    /// A keeper's switch off an account that empties inside the horizon
    /// opens a lead before the latest moment, worked out at the high band.  The
    /// pane runs below it, the next reading finds more left than the high
    /// band foresaw and the moment worked out again lies later: the window
    /// stays where it stood, so the switch comes by the moment first
    /// placed, while a plan searched afresh on the same reading opens later.
    #[test]
    fn sched_level2_a_late_window_opens_no_later_than_it_stood() {
        let mut a = [acct(1, 0.1, 0.0, 100.0), acct(2, 0.9, 0.0, 120.0)];
        a[0].spare = 0.0;
        let p = [pane(10, 1, false, 0.0, 0.01)];
        let mut st = Standing::default();
        let first = pass::full(&mut st, &input(&a, &p), 1, 0);
        let sw = *first.plan.switches.iter().find(|s| s.sid == 10).expect("a switch off P1");
        assert!(sw.late && sw.t_open > 1.0, "{sw:?}");
        let open_at = st.switches[0].open_at;
        // an hour on, the pane used half its level
        a[0].q.r -= 0.005;
        let now = 3600;
        let fresh = plan(&input(&a, &p), None);
        let later = fresh.switches.iter().find(|s| s.sid == 10).expect("still a switch off P1");
        assert!(now + (later.t_open * 3600.0) as i64 > open_at, "searched afresh it opens later: {later:?}");
        let r = pass::full(&mut st, &input(&a, &p), 2, now);
        let held = r.plan.switches.iter().find(|s| s.sid == 10).expect("the switch stands");
        assert!(now + (held.t_open * 3600.0).round() as i64 <= open_at, "{held:?} against {open_at}");
        assert!(st.switches.iter().any(|s| s.sid == 10 && s.open_at <= open_at));
    }

    /// Under full the same switch is no keeper's: its window is re-timed
    /// from each pass, so it opens as a plan searched afresh opens it.
    #[test]
    fn sched_level2_full_does_not_hold_a_late_window() {
        let mut a = [acct(1, 0.1, 0.0, 100.0), acct(2, 0.9, 0.0, 120.0)];
        a[0].spare = 0.0;
        let p = [pane(10, 1, false, 0.0, 0.01)];
        let mut st = Standing::default();
        let mut i = input(&a, &p);
        i.limits = Limits::FULL;
        i.pi = i.limits.pi(0.5);
        let first = pass::full(&mut st, &i, 1, 0);
        let sw = *first.plan.switches.iter().find(|s| s.sid == 10).expect("a switch off P1");
        assert!(!sw.late, "{sw:?}");
        let open_at = st.switches[0].open_at;
        // an hour on, the pane used half its level
        a[0].q.r -= 0.005;
        let now = 3600;
        let mut i = input(&a, &p);
        i.limits = Limits::FULL;
        i.pi = i.limits.pi(0.5);
        let r = pass::full(&mut st, &i, 2, now);
        let s = r.plan.switches.iter().find(|s| s.sid == 10).expect("the switch stands");
        assert!(now + (s.t_open * 3600.0).round() as i64 > open_at, "{s:?} against {open_at}");
    }

    /// A search with no standing plan worked out, as after its windows
    /// stopped holding, that finds the standing structure again changes
    /// nothing and keeps the id; another structure is a change.
    #[test]
    fn sched_level2_the_standing_structure_found_again_is_no_change() {
        let mut a = [acct(1, 0.4, 0.4, 100.0), acct(2, 0.6, 0.0, 120.0)];
        a[0].spare = 0.0;
        let p = [pane(10, 1, false, 0.0, 0.004)];
        let mut st = Standing::default();
        let first = pass::full(&mut st, &input(&a, &p), 1, 1000);
        assert!(matches!(first.verdict, Some(Verdict::Adopted { changed: 1 })), "{:?}", first.verdict);
        let id = st.id;
        assert_eq!(st.weigh(&first.plan, None, false, 2, 1002), Verdict::Adopted { changed: 0 });
        assert_eq!(st.id, id);
        assert!(st.switches.iter().all(|s| s.open_at >= 1002), "re-timed from the search's windows");
        st.switches.clear();
        assert_eq!(st.weigh(&first.plan, None, false, 3, 1004), Verdict::Adopted { changed: 1 });
        assert_ne!(st.id, id);
    }
}
