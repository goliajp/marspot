//! C2 on record, judged: (a) the decisions the shell logged, decided
//! alike at the same second beside the record; (b) the moves the main
//! thread would carry out set against the record's within `EXEC_S`,
//! overall and per kind; (c) each move the run carries out on a decision
//! the shell also made, where the record has no such move within
//! `EXEC_S`, given its cause from the shell's own log; and the free run
//! of today's rule, its moves per day per kind against the record's.

use std::collections::BTreeMap;

use super::beside::{Beside, Carry};
use crate::sched::sim::trace::get;

/// A move carried out matches the record's within this, seconds.
pub const EXEC_S: i64 = 300;
/// (a): decisions alike.
pub const SAME: f64 = 0.95;
/// (b): moves matched, overall and per kind with `KIND_N` or more.
pub const EXEC_ALL: f64 = 0.90;
pub const EXEC_KIND: f64 = 0.80;
pub const KIND_N: usize = 3;
/// The free run's moves per day per kind within this of the record's.
pub const PER_DAY: f64 = 0.25;

/// A move: when, pane, to, why.
pub type Move = (i64, u64, u8, String);

/// (c): a move the run carries out on a decision the shell made too,
/// that the record does not have.
pub struct Held {
    pub carry: Carry,
    /// The shell's own lines about the pane around then.
    pub evidence: Vec<String>,
    /// Why the shell's main thread did not carry it out; `None`: not found.
    pub cause: Option<String>,
}

pub struct OnRecord {
    pub beside: Beside,
    /// Per kind: the record's moves, matched.
    pub kinds: BTreeMap<String, (usize, usize)>,
    pub unmatched: Vec<Move>,
    pub sim_only: Vec<Carry>,
    pub held: Vec<Held>,
}

impl OnRecord {
    pub fn same(&self) -> f64 {
        self.beside.same as f64 / self.beside.looked.max(1) as f64
    }

    pub fn matched(&self) -> (usize, usize) {
        self.kinds.values().fold((0, 0), |a, k| (a.0 + k.0, a.1 + k.1))
    }

    pub fn pass(&self) -> [bool; 3] {
        let (n, hit) = self.matched();
        let kinds = self.kinds.values().all(|k| k.0 < KIND_N || k.1 as f64 >= EXEC_KIND * k.0 as f64);
        [self.same() >= SAME, n > 0 && hit as f64 >= EXEC_ALL * n as f64 && kinds, self.held.iter().all(|h| h.cause.is_some())]
    }
}

/// Today's rule's moves in the record over `(t0, t1)`, every kind.
pub fn recorded(all: &[(i64, &str, &str)], agent: &str, (t0, t1): (i64, i64)) -> Vec<Move> {
    all.iter()
        .filter(|r| r.1 == "move" && (t0..=t1).contains(&r.0) && get(r.2, "agent") == Some(agent) && get(r.2, "by") == Some("rule"))
        .filter_map(|r| Some((r.0, get(r.2, "sid")?.parse().ok()?, get(r.2, "acct")?.strip_prefix('P')?.parse().ok()?, get(r.2, "why")?.to_string())))
        .collect()
}

/// The record's moves against the run's carried out, each used once;
/// `log`: the shell's log, `gates`: its main thread's answers (`live::gates`).
pub fn judge(beside: Beside, rec: &[Move], decided: impl Fn(&Carry) -> bool, (log, gates): (&[(i64, &str)], &[(i64, u64, &str)])) -> OnRecord {
    let mut kinds: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let mut used = vec![false; beside.carries.len()];
    let mut unmatched = Vec::new();
    for r in rec {
        let near = beside.carries.iter().enumerate().filter(|(i, c)| !used[*i] && c.1 == r.1 && c.2 == r.2 && (c.0 - r.0).abs() <= EXEC_S).min_by_key(|(_, c)| (c.0 - r.0).abs());
        let k = kinds.entry(r.3.clone()).or_default();
        k.0 += 1;
        match near {
            Some((i, _)) => {
                used[i] = true;
                k.1 += 1;
            }
            None => unmatched.push(r.clone()),
        }
    }
    let sim_only: Vec<Carry> = beside.carries.iter().zip(&used).filter(|(_, u)| !**u).map(|(c, _)| c.clone()).collect();
    let held = sim_only.iter().filter(|c| c.3 != "out" && decided(c)).map(|c| held(c, log, gates)).collect();
    OnRecord { beside, kinds, unmatched, sim_only, held }
}

/// The shell's lines about the main thread holding a move.
const HOLDS: [&str; 4] = ["rebalance.waiting", "quota.leave_waits", "rebalance.boundary", "quota.leave_nowhere"];

/// The main thread's answers about pane `c.1` while the run's move
/// stood: the one standing when the run carried it out, and those up to
/// `EXEC_S` after.
pub fn standing<'a>(gates: &[(i64, u64, &'a str)], c: &Carry) -> Vec<(i64, u64, &'a str)> {
    let mine = || gates.iter().filter(|g| g.1 == c.1);
    let before = mine().take_while(|g| g.0 <= c.0).last();
    before.into_iter().chain(mine().filter(|g| g.0 > c.0 && g.0 <= c.0 + EXEC_S)).copied().collect()
}

/// Why the shell did not carry out `c`: the first veto its main thread
/// answered while the run's move stood; else the first reason its own
/// log lines about pane `c.1` give, from `EXEC_S` before the run carried
/// it out to `EXEC_S` after.
fn held(c: &Carry, log: &[(i64, &str)], gates: &[(i64, u64, &str)]) -> Held {
    let answers = standing(gates, c);
    let vetoed = answers.iter().find(|g| get(g.2, "veto").is_some_and(|v| v != "-") || g.2 == "to=-");
    let mut evidence: Vec<String> = answers.iter().map(|g| format!("{} gate {}", g.0, g.2)).collect();
    let sid = format!("sid={} ", c.1);
    let lo = log.partition_point(|l| l.0 < c.0 - EXEC_S);
    evidence.extend(log[lo..].iter().take_while(|l| l.0 <= c.0 + EXEC_S).filter(|l| l.1.contains(&sid) && HOLDS.iter().any(|h| l.1.contains(h))).map(|l| format!("{} {}", l.0, l.1)));
    // the veto and what the gate read of the pane, after `veto=<v> `
    let from_gate = vetoed.map(|g| match get(g.2, "veto") {
        Some(v) => format!("held: {v} ({})", g.2.split_once(" veto=").and_then(|x| x.1.split_once(' ')).map_or("", |x| x.1)),
        None => "held: no move stood".to_string(),
    });
    let cause = from_gate.or_else(|| evidence.iter().filter(|e| !e.contains(" gate ")).find_map(|e| {
        e.split_once("waits: ").map(|(_, w)| format!("held: {w}")).or_else(|| e.split_once(" why=").map(|(_, w)| format!("held: {}", w.split(' ').next().unwrap_or(w))))
    }));
    Held { carry: c.clone(), evidence, cause }
}

/// A shell log (`time\tms\tlevel\tlayer\tpid\tthread\tevent\tdetail`) as
/// (unix second, event and detail), ascending.
pub fn shell_log(text: &str) -> Vec<(i64, &str)> {
    let mut out: Vec<(i64, &str)> = text
        .lines()
        .filter_map(|l| {
            let mut f = l.splitn(7, '\t');
            let ms: i64 = f.nth(1)?.parse().ok()?;
            (f.nth(1)? == "shell").then_some(())?;
            Some((ms / 1000, f.nth(2)?))
        })
        .collect();
    out.sort_by_key(|x| x.0);
    out
}

/// Per kind: the record's moves a day and the free run's, over `days`.
pub fn per_day(rec: &[Move], run: &[(i64, String)], days: f64) -> BTreeMap<String, (f64, f64, bool)> {
    let mut n: BTreeMap<String, [usize; 2]> = BTreeMap::new();
    rec.iter().for_each(|m| n.entry(m.3.clone()).or_default()[0] += 1);
    run.iter().for_each(|m| n.entry(m.1.clone()).or_default()[1] += 1);
    n.into_iter()
        .map(|(k, [r, s])| {
            let (r, s) = (r as f64 / days, s as f64 / days);
            (k, (r, s, (s - r).abs() <= PER_DAY * r + 1e-9))
        })
        .collect()
}
