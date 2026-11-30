//! The accounts' use from outside this machine (`sched::external`) as a
//! load of the calibration run: one pane per account that stays where
//! it is born, using between two readings of the account what the
//! estimate said at the first of them.  So the run's account at any
//! moment holds only what was known before it, and C1 judged with it
//! tests the estimate rather than fitting it.

use std::collections::BTreeMap;

use super::readings::{Reading, between};
use crate::sched::external::{External, FULL, Rate, Span};
use crate::sched::sim::acct::KAPPA;
use crate::sched::sim::script::{PaneScript, Quota, Script, Turn};
use crate::sched::sim::trace::{acct, get};

/// The estimate's weight halves over this many hours.
pub const HALF_LIFE_H: f64 = 48.0;

/// A pane from outside is this plus its account.
pub const SID: u64 = crate::sched::sim::script::OUTSIDE_SID;

const CELL_S: i64 = 300;

/// Local use per account: cell start, weeks of Fable and other models.
pub type Local = BTreeMap<u8, Vec<(i64, [f64; 2])>>;

/// The `use` rows of `agent` in points, by account.
pub fn local(rows: &[(i64, &str, &str)], agent: &str) -> Local {
    let mut by: BTreeMap<u8, BTreeMap<i64, [f64; 2]>> = BTreeMap::new();
    for &(t, kind, kv) in rows {
        if kind != "use" || get(kv, "agent") != Some(agent) {
            continue;
        }
        let (Some(a), Some(pts)) = (acct(kv), get(kv, "pts").and_then(|x| x.parse::<f64>().ok())) else { continue };
        let c = usize::from(get(kv, "class") != Some("fable"));
        by.entry(a).or_default().entry(t - t.rem_euclid(CELL_S)).or_default()[c] += pts / 100.0;
    }
    by.into_iter().map(|(a, m)| (a, m.into_iter().collect())).collect()
}

/// Local use in (a, b], a cell counted by the part of it inside.
pub fn local_in(cells: &[(i64, [f64; 2])], a: i64, b: i64) -> [f64; 2] {
    let mut out = [0.0; 2];
    let from = cells.partition_point(|c| c.0 + CELL_S <= a);
    for (c, w) in cells[from..].iter().take_while(|c| c.0 < b) {
        let part = ((b.min(c + CELL_S) - a.max(*c)).max(0)) as f64 / CELL_S as f64;
        out[0] += w[0] * part;
        out[1] += w[1] * part;
    }
    out
}

/// What the estimate gave each account from one reading to the next
/// (unix seconds, weeks an hour), and where it stood at the end.
pub struct Estimates {
    pub steps: BTreeMap<u8, Vec<(i64, i64, [f64; 2])>>,
    pub last: BTreeMap<u8, Rate>,
}

/// The estimate, reading by reading, over `readings` (in time order);
/// `local` says what local sessions used on an account between two
/// unix seconds, weeks of Fable and other models.
pub fn estimate(readings: &[Reading], local: impl Fn(u8, i64, i64) -> [f64; 2]) -> Estimates {
    let mut ext = External::new(HALF_LIFE_H, KAPPA);
    let mut by: BTreeMap<u8, Vec<&Reading>> = BTreeMap::new();
    for r in readings {
        by.entry(r.acct).or_default().push(r);
    }
    let mut steps: BTreeMap<u8, Vec<(i64, i64, [f64; 2])>> = BTreeMap::new();
    for (id, rs) in &by {
        for w in rs.windows(2) {
            let (a, b) = (w[0], w[1]);
            let rate = ext.rate(*id).map_or([0.0; 2], |r| r.per_h);
            steps.entry(*id).or_default().push((a.at, b.at, rate));
            if between(a, b).is_some() || b.at <= a.at {
                continue;
            }
            let open = |x: f64, y: f64| (x < FULL && y < FULL).then_some(y - x);
            let meter = [open(a.week, b.week), open(a.fable, b.fable)];
            ext.observe(*id, Span { to: b.at, hours: (b.at - a.at) as f64 / 3600.0, meter, local: local(*id, a.at, b.at) });
        }
    }
    let last = by.keys().filter_map(|id| Some((*id, ext.rate(*id)?))).collect();
    Estimates { steps, last }
}

/// `s` with a pane from outside on every account the estimate covers,
/// its speed never below nothing; returns the weeks each was given.
pub fn add(s: &mut Script, e: &Estimates, origin: i64) -> BTreeMap<u8, f64> {
    let mut given = BTreeMap::new();
    for (id, steps) in &e.steps {
        let turns: Vec<Turn> = steps
            .iter()
            .map(|(a, b, r)| ((a - origin).max(0), (b - origin).min(s.end), r.map(|x| x.max(0.0))))
            .filter(|(a, b, _)| b > a)
            .map(|(at, until, rate)| Turn { at, until, rate, attended: false, rest: false })
            .collect();
        let Some(first) = turns.first().map(|t| t.at) else { continue };
        *given.entry(*id).or_default() += turns.iter().map(|t| (t.rate[0] + t.rate[1]) * (t.until - t.at) as f64 / 3600.0).sum::<f64>();
        s.panes.push(PaneScript { sid: SID + u64::from(*id), quota: Quota::Window, on: *id, fable_main: false, born: first, end: s.end, ctx: 0, ctx_per_week: 0.0, turns });
    }
    given
}

/// The estimate over a whole trace, local use as its used rows say.
pub fn of_trace(text: &str) -> Option<Estimates> {
    let rows = crate::sched::sim::trace::rows(text);
    let agent = crate::sched::sim::trace::points_agent(&rows)?;
    let (rs, _) = super::readings::readings(&rows, agent);
    let local = local(&rows, agent);
    Some(estimate(&rs, |id, a, b| local.get(&id).map_or([0.0; 2], |c| local_in(c, a, b))))
}
