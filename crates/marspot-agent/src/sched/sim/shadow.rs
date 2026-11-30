//! Today's rule deciding beside the record: the panes sit where the
//! record put them, the rule's day and hour count the record's moves,
//! and at each moment the shell logged a decision the run writes what
//! the rule reads and decides of that pane, acting on nothing.  Set
//! against the shell's logged inputs, a difference is one of input,
//! since the rule itself is the same code (`sched-sim rules`).

use crate::quota::Class;
use crate::quota::replay::{Inputs, Kind};
use crate::sched::drive::{Actions, Obs, Policy};

use super::policy::Driver;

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
    /// The feed as the shell read it: when the row came, account, week
    /// and Fable used, when the week renews; ascending.
    pub readings: Vec<(i64, u8, f64, f64, i64)>,
}

impl Shadow {
    /// Account `id` refuses a pane at `t` as the shell's feed had it: its
    /// week used up, or its Fable for a pane on Fable.
    pub fn out(&self, t: i64, id: u8, fable: bool) -> bool {
        let upto = self.readings.partition_point(|r| r.0 <= t);
        self.readings[..upto].iter().rev().find(|r| r.1 == id).is_some_and(|r| r.2 >= 1.0 || (fable && r.3 >= 1.0))
    }

    /// The accounts as the shell's feed last had them at `t`, measured at `at`.
    pub fn quants(&self, t: i64, at: i64, ids: impl Iterator<Item = u8>) -> Vec<crate::quota::Quant> {
        let upto = self.readings.partition_point(|r| r.0 <= t);
        ids.map(|id| {
            let r = self.readings[..upto].iter().rev().find(|r| r.1 == id);
            let (week, fable, renews) = r.map_or((1.0, 1.0, at), |r| (r.2, r.3, r.4));
            let left = 1.0 - week;
            let h = (renews - at) as f64 / 3600.0;
            crate::quota::Quant { id, r: left, f: super::acct::KAPPA * (1.0 - fable), t: h, tf: h, open: left > 0.0, stale: false }
        })
        .collect()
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
        for x in scene.iter_mut().flat_map(|s| s.panes.iter_mut()) {
            x.out = sh.out(now, x.profile, x.class == Class::Restricted);
        }
        let o = Obs { today: scene.as_ref(), ..*o };
        let mut out = Actions::default();
        self.today.step(&o, &mut out);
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

/// The inputs two lines read, field by field: the names of the fields
/// that differ (`acc.P3.r`, `rate`, `day`, …).
pub fn differ(rec: &str, sim: &str) -> Vec<String> {
    let mut d = Vec::new();
    let (Some(a), Some(b)) = (Inputs::decode(rec), Inputs::decode(sim)) else {
        return vec!["kind".to_string()];
    };
    let near = |x: f64, y: f64, tol: f64| (x - y).abs() <= tol.max(1e-9);
    let mut f = |name: String, same: bool| {
        if !same {
            d.push(name);
        }
    };
    f("here".into(), a.here == b.here);
    f("class".into(), a.mover.class == b.mover.class);
    f("rate".into(), near(a.mover.rate, b.mover.rate, 0.1 * a.mover.rate.abs()));
    f("bf".into(), near(a.b_f, b.b_f, 0.1 * a.b_f.abs()));
    f("bn".into(), near(a.b_n, b.b_n, 0.1 * a.b_n.abs()));
    for q in &a.accounts {
        let Some(r) = b.accounts.iter().find(|r| r.id == q.id) else {
            f(format!("acc.P{}", q.id), false);
            continue;
        };
        f(format!("acc.P{}.r", q.id), near(q.r, r.r, 0.015));
        f(format!("acc.P{}.f", q.id), near(q.f, r.f, 0.015));
        f(format!("acc.P{}.t", q.id), near(q.t, r.t, 0.5));
        f(format!("acc.P{}.open", q.id), q.open == r.open);
    }
    let rule = |l: &str, k: &str| l.split(' ').find_map(|w| w.strip_prefix(k)?.strip_prefix('=')).map(str::to_string);
    f("day".into(), rule(rec, "day") == rule(sim, "day"));
    match (&a.kind, &b.kind) {
        (Kind::Rest { keeper, since_move_h, left, band_last_hour, stale_feed, speed_known, keeps_restricted, moves_week, .. }, Kind::Rest { keeper: k2, since_move_h: s2, left: l2, band_last_hour: b2, stale_feed: st2, speed_known: sk2, keeps_restricted: kr2, moves_week: w2, .. }) => {
            f("keeper".into(), keeper == k2);
            f("since".into(), match (since_move_h, s2) {
                (Some(x), Some(y)) => near(*x, *y, 0.1),
                (x, y) => x.is_none() && y.is_none(),
            });
            f("left".into(), left.iter().map(|x| x.0).eq(l2.iter().map(|x| x.0)));
            f("band".into(), band_last_hour == b2);
            f("stale_feed".into(), stale_feed == st2);
            f("known".into(), speed_known == sk2);
            f("keeps".into(), keeps_restricted == kr2);
            // lines written before the weekly count carry none
            f("week".into(), !rec.contains(" week=") || moves_week == w2);
        }
        (Kind::Out { .. }, Kind::Out { .. }) => {}
        _ => f("kind".into(), false),
    }
    d
}

/// The groups of inputs that each alone, taken from `sim` into `rec`,
/// turn the shell's decision into the run's: what made them differ.
pub fn attribute(rec: &str, sim: &str) -> Vec<&'static str> {
    use crate::quota::replay::Rule;
    let (Some(a), Some(b)) = (Inputs::decode(rec), Inputs::decode(sim)) else { return vec!["kind"] };
    let decide = |i: &Inputs, rule: Rule| i.decide_by(&i.plan(), rule);
    let target = decide(&b, Rule::of_line(sim));
    let mut out = Vec::new();
    let swap = |g: &str| -> (Inputs, Rule) {
        let mut x = a.clone();
        let mut rule = Rule::of_line(rec);
        let acc = |x: &mut Inputs, f: &dyn Fn(&mut crate::quota::Quant, &crate::quota::Quant)| {
            for q in x.accounts.iter_mut() {
                if let Some(r) = b.accounts.iter().find(|r| r.id == q.id) {
                    f(q, r);
                }
            }
        };
        match g {
            "open" => acc(&mut x, &|q, r| q.open = r.open),
            "f" => acc(&mut x, &|q, r| q.f = r.f),
            "r" => acc(&mut x, &|q, r| q.r = r.r),
            "t" => acc(&mut x, &|q, r| (q.t, q.tf) = (r.t, r.tf)),
            "loads" => x.loads = b.loads.clone(),
            "demand" => (x.b_f, x.b_n) = (b.b_f, b.b_n),
            "mover" => x.mover = b.mover,
            "here" => x.here = b.here,
            "day" => rule = Rule::of_line(sim),
            "rest" => x.kind = b.kind.clone(),
            _ => {}
        }
        (x, rule)
    };
    for g in ["open", "f", "r", "t", "loads", "demand", "mover", "here", "day", "rest"] {
        let (x, rule) = swap(g);
        if decide(&x, rule) == target {
            out.push(g);
        }
    }
    out
}
