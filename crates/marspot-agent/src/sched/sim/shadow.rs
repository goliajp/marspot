//! Today's rule deciding beside the record: the panes sit where the
//! record put them, the rule's day and hour count the record's moves,
//! and at each moment the shell logged a decision the run writes what
//! the rule reads and decides of that pane, acting on nothing.  Set
//! against the shell's logged inputs, a difference is one of input,
//! since the rule itself is the same code (`sched-sim rules`).

use std::collections::BTreeMap;

use crate::quota::Class;
use crate::quota::replay::Inputs;
use crate::sched::drive::{Actions, Obs, Policy};

use super::policy::Driver;

/// One reading of an account as the shell's feed had it: when the row
/// came, week and Fable used, when the week renews, whether it answers.
pub type Reading = (i64, f64, f64, i64, bool);

/// What a shadow run is given, simulated seconds.
#[derive(Clone, Debug, Default)]
pub struct Shadow {
    /// When the shell logged a decision, and of which pane; ascending.
    pub looks: Vec<(i64, u64)>,
    /// The record's moves of today's rule counted against the day, and
    /// against the hourly band.
    pub day: Vec<i64>,
    pub band: Vec<i64>,
    /// The record's moves of today's rule that were no refused pane's:
    /// when, pane; ascending.
    pub resting: Vec<(i64, u64)>,
    /// The feed as the shell read it, per account, ascending.
    pub readings: BTreeMap<u8, Vec<Reading>>,
    /// The Fable window's worth the shell's decisions read, from each
    /// moment on; ascending.
    pub kappas: Vec<(i64, f64)>,
    /// Each pane's use as the shell's own `used` lines wrote it: when the
    /// line was written, class, weeks; ascending.  Empty: the run's own.
    pub uses: BTreeMap<u64, Vec<(i64, Class, f64)>>,
    /// Each pane's class as the shell's lines report it, from each
    /// moment on; ascending.
    pub classes: BTreeMap<u64, Vec<(i64, Class)>>,
    /// When each pane was told it reached a limit, as the shell logged it.
    pub refusals: BTreeMap<u64, Vec<i64>>,
    /// When the shell had each pane, from its first binding to its end:
    /// a pane's replies are put in five-minute cells, so the run has it
    /// alive from its first cell to its last cell's end.
    pub lives: BTreeMap<u64, (i64, i64)>,
    /// When the shell let go of each pane (`bound` with no account):
    /// it forgets what the pane used; ascending.
    pub gone: BTreeMap<u64, Vec<i64>>,
    /// When the shell bound each pane to an account; ascending.
    pub binds: BTreeMap<u64, Vec<i64>>,
    /// When the shell started anew; ascending.
    pub restarts: Vec<i64>,
    /// When each pane was marked as needing Fable; ascending.
    pub marks: BTreeMap<u64, Vec<i64>>,
    /// Each pane's context as the shell's lines last read it; ascending.
    pub contexts: BTreeMap<u64, Vec<(i64, u64)>>,
}

/// A mark holds twelve hours, and the rule keeps a pane marked a day after.
const MARKED_S: i64 = 36 * 3600;

impl Shadow {
    /// Pane `sid` is marked at `t`, or its mark ended under a day ago.
    pub fn marked(&self, sid: u64, t: i64) -> bool {
        self.marks.get(&sid).is_some_and(|v| v[..v.partition_point(|m| *m <= t)].last().is_some_and(|m| t - m < MARKED_S))
    }

    /// The shell started anew in `(from, to]`.
    pub fn restarted(&self, from: i64, to: i64) -> bool {
        self.restarts.partition_point(|t| *t <= from) < self.restarts.partition_point(|t| *t <= to)
    }

    /// The shell had pane `sid` at `t` (a pane the record does not
    /// place, it had whenever the run has it).
    pub fn had(&self, sid: u64, t: i64) -> bool {
        self.lives.get(&sid).is_none_or(|l| l.0 <= t && t < l.1)
    }

    /// Account `id`'s last reading at `t`.
    fn last(&self, t: i64, id: u8) -> Option<&Reading> {
        let v = self.readings.get(&id)?;
        v[..v.partition_point(|r| r.0 <= t)].last()
    }

    /// The Fable window's worth the shell read at `t`.
    pub fn kappa(&self, t: i64) -> f64 {
        self.kappas[..self.kappas.partition_point(|k| k.0 <= t)].last().map_or(super::acct::KAPPA, |k| k.1)
    }

    /// Account `id` refuses pane `sid` at `t` as the shell had it: the
    /// feed has its week used up, or its Fable for a pane on Fable, or
    /// it refusing for more than another model's window; or the pane was
    /// refused after the account's last reading.
    pub fn out(&self, t: i64, id: u8, sid: u64, fable: bool) -> bool {
        let r = self.last(t, id);
        let told = self.refusals.get(&sid).and_then(|v| v[..v.partition_point(|x| *x <= t)].last().copied());
        let refusing = |r: &Reading| !r.4 && !(r.2 >= 1.0 && !fable);
        r.is_some_and(|r| r.1 >= 1.0 || (fable && r.2 >= 1.0) || refusing(r)) || told.is_some_and(|at| r.is_none_or(|r| at > r.0))
    }

    /// Pane `sid`'s class as the shell's lines last reported it at `t`.
    pub fn class(&self, t: i64, sid: u64) -> Option<Class> {
        let v = self.classes.get(&sid)?;
        v[..v.partition_point(|c| c.0 <= t)].last().map(|c| c.1)
    }

    /// Pane `p`'s use lines the shell wrote after `p.live_upto` up to
    /// `to` go into its measured use, watched from each binding; a pane
    /// the shell let go of (`gone`) starts over from there, as the shell
    /// forgets it.  The first feed starts from nothing.
    pub fn feed(&self, p: &mut super::state::Pane, to: i64) {
        if to <= p.live_upto {
            return;
        }
        let mut from = p.live_upto;
        let within = |v: &[i64]| v.partition_point(|x| *x <= from)..v.partition_point(|x| *x <= to);
        if from == i64::MIN {
            p.used = crate::quota::speed::PaneUse::default();
        }
        if let Some(g) = self.gone.get(&p.sid).and_then(|v| v[within(v)].last().copied()) {
            p.used = crate::quota::speed::PaneUse::default();
            from = g;
        }
        let within = |v: &[i64]| v.partition_point(|x| *x <= from)..v.partition_point(|x| *x <= to);
        if let Some(b) = self.binds.get(&p.sid).and_then(|v| v[within(v)].first().copied()) {
            p.used.watched(b);
        }
        for (at, class, w) in self.used(p.sid, from, to) {
            p.used.add(*at, *class, *w);
        }
        p.live_upto = to;
    }

    /// Each live pane's use as the shell wrote it up to `now`, and its
    /// speeds at `now`, as the shell reads them at every scan.
    pub fn refresh(&self, st: &mut super::state::State, now: i64) {
        for &k in &st.live {
            st.panes[k].hidden = !self.had(st.panes[k].sid, now);
        }
        if self.uses.is_empty() {
            return;
        }
        for &k in &st.live {
            let p = &mut st.panes[k];
            self.feed(p, now);
            let class = self.class(now, p.sid).unwrap_or(if p.fable_main { Class::Restricted } else { Class::Plain });
            p.speed = p.used.rate_or_default(now, class);
        }
    }

    /// The accounts as the shell's feed last had them at `t`, measured at `at`.
    pub fn quants(&self, t: i64, at: i64, ids: impl Iterator<Item = u8>) -> Vec<crate::quota::Quant> {
        let kappa = self.kappa(t);
        ids.map(|id| {
            let (week, fable, renews, open) = self.last(t, id).map_or((1.0, 1.0, at, false), |r| (r.1, r.2, r.3, r.4));
            let left = 1.0 - week;
            let h = (renews - at) as f64 / 3600.0;
            crate::quota::Quant { id, r: left, f: kappa * (1.0 - fable), t: h, tf: h, open, stale: false, window_unread: false, five: None }
        })
        .collect()
    }

    /// Pane `sid`'s use the shell wrote in `(from, to]`.
    pub fn used(&self, sid: u64, from: i64, to: i64) -> &[(i64, Class, f64)] {
        let Some(v) = self.uses.get(&sid) else { return &[] };
        &v[v.partition_point(|u| u.0 <= from)..v.partition_point(|u| u.0 <= to)]
    }

    /// The record moved pane `sid` at `t` and it could answer then.
    pub fn resting_move(&self, t: i64, sid: u64) -> bool {
        self.resting.binary_search(&(t, sid)).is_ok()
    }
}

impl Driver {
    /// One pass of today's rule beside the record: what it reads and
    /// decides of each pane the shell logged now, and what the main
    /// thread would carry out, written and not acted on.
    pub(super) fn shadow_step(&mut self, o: &Obs<'_>, now: i64) {
        let Some(sh) = self.shadow.as_ref() else { return };
        self.today.day = sh.day.iter().copied().filter(|t| *t <= now).collect();
        self.today.band = sh.band.iter().copied().filter(|t| *t <= now).collect();
        let lo = sh.looks.partition_point(|l| l.0 < now);
        let looked: Vec<u64> = sh.looks[lo..].iter().take_while(|l| l.0 == now).map(|l| l.1).collect();
        self.today.keep = !looked.is_empty();
        // a pane is out where the shell's feed had its account refusing it
        let mut scene = o.today.cloned();
        for s in scene.iter_mut() {
            for (x, row) in s.panes.iter_mut().zip(s.table.iter_mut()) {
                // the shell judges a pane out by its reported class, places it by `class_of`
                let reported = sh.class(now, x.sid).unwrap_or(x.class);
                x.class = crate::sched::drive::today::class_of(reported, x.f);
                row.1 = x.class;
                x.out = sh.out(now, x.profile, x.sid, reported == Class::Restricted);
                x.marked = sh.marked(x.sid, now);
                if let Some(v) = sh.contexts.get(&x.sid)
                    && let Some(c) = v[..v.partition_point(|c| c.0 <= now)].last()
                {
                    x.tokens = Some(c.1);
                }
            }
        }
        let scene = scene.map(|s| s.with_kappa(sh.kappa(now)));
        let o = Obs { today: scene.as_ref(), ..*o };
        let mut out = Actions::default();
        self.today.step(&o, &mut out);
        if let Some(s) = scene.as_ref().filter(|_| !looked.is_empty()) {
            // the scan's panes in order, each with where the run sends it
            let row = |(x, d): (&crate::sched::drive::today::Pane, &(u64, Option<Inputs>, crate::quota::replay::Rule, Option<(u8, crate::quota::replay::Why)>))| {
                let to = d.3.filter(|t| t.1.resting()).map_or(0, |t| t.0);
                format!("{}:{}:{}:{}:{to}", x.sid, x.profile, x.f, x.n)
            };
            let rows: Vec<String> = s.panes.iter().zip(&self.today.decided).map(row).collect();
            self.log.push((now, "sim.table", rows.join(";")));
        }
        for (sid, inputs, rule, to) in std::mem::take(&mut self.today.decided) {
            if !looked.contains(&sid) {
                continue;
            }
            let to = to.map_or("stay".to_string(), |(t, w)| format!("P{t}({})", w.word()));
            let i = inputs.map_or("none".to_string(), |i| i.encode());
            self.log.push((now, "sim.look", format!("sid={sid} to={to} {i}{}", rule.words())));
        }
        for (sid, to, why) in out.moves {
            self.log.push((now, "sim.carry", format!("sid={sid} to={to} why={}", why.word())));
        }
    }
}
