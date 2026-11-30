//! A trace cut to the span its readings cover, as a script with what a
//! calibration run needs besides: where the record moved each pane,
//! the accounts after each reset, the reading moments.
//!
//! The run starts at the first reading (or `from`, if later), each
//! account as that reading says.  A pane open then is born at that
//! moment on the account the record has it on; after it, wherever a
//! row of the pane names another account (its `pane`, `turn`,
//! `boundary`, `move` or `refused` rows; `use` rows are stamped at the
//! start of their five minutes and are not read for this), the record
//! moved it there.

use std::collections::BTreeMap;

use super::readings::{Break, Reading, readings, segments};
use crate::sched::sim::acct::KAPPA;
use crate::sched::sim::engine::Before;
use crate::sched::sim::script::Script;
use crate::sched::sim::trace::{self, acct, get};

pub struct Cut {
    pub script: Script,
    /// Unix second simulated second 0 is.
    pub origin: i64,
    /// The span, unix seconds.
    pub from: i64,
    pub to: i64,
    /// Recorded moves, simulated seconds: when, pane, account.
    pub moves: Vec<(i64, u64, u8)>,
    /// Each account after a reset, simulated seconds: when, account,
    /// week and window left (weeks).
    pub sets: Vec<(i64, u8, f64, f64)>,
    /// Reading moments, simulated seconds, ascending.
    pub probes: Vec<i64>,
    pub readings: Vec<Reading>,
    pub breaks: Vec<(i64, u8, Break, Reading)>,
    /// Reading rows that repeated one.
    pub dropped: usize,
    pub agent: String,
    /// What the record says came before the start.
    pub before: Before,
}

/// Each pane's accounts over time, from the rows that stamp the moment exactly.
fn timeline(rows: &[(i64, &str, &str)], agent: &str) -> BTreeMap<u64, Vec<(i64, u8)>> {
    let mut by: BTreeMap<u64, Vec<(i64, u8)>> = BTreeMap::new();
    for &(t, kind, kv) in rows {
        if !matches!(kind, "pane" | "turn" | "boundary" | "move" | "refused") || get(kv, "agent") != Some(agent) {
            continue;
        }
        let (Some(sid), Some(a)) = (get(kv, "sid").and_then(|x| x.parse::<u64>().ok()), acct(kv)) else { continue };
        by.entry(sid).or_default().push((t, a));
    }
    for v in by.values_mut() {
        marspot_sort::by_key(v, |x| x.0);
    }
    by
}

/// The pane rows of `rows` that open a pane: pane number, main class.
fn classes<'a>(rows: &[(i64, &str, &'a str)], agent: &str) -> BTreeMap<u64, &'a str> {
    let mut by = BTreeMap::new();
    for &(_, kind, kv) in rows {
        if kind == "pane" && get(kv, "agent") == Some(agent) && get(kv, "end").is_none()
            && let (Some(sid), Some(c)) = (get(kv, "sid").and_then(|x| x.parse::<u64>().ok()), get(kv, "class"))
        {
            by.entry(sid).or_insert(c);
        }
    }
    by
}

/// `text` cut to [first reading or `from`, `to`].
pub fn cut(text: &str, from: Option<i64>, to: Option<i64>) -> Result<Cut, String> {
    let all = trace::rows(text);
    let agent = trace::points_agent(&all).ok_or("no use counted in points")?.to_string();
    let (rs, dropped) = readings(&all, &agent);
    let first = rs.first().ok_or("no readings of the windowed accounts")?.row;
    let t0 = from.map_or(first, |f| f.max(first));
    let t1 = to.unwrap_or(i64::MAX).min(all.iter().map(|r| r.0).max().unwrap_or(t0));
    let kept: std::collections::BTreeSet<(i64, u8)> = rs.iter().map(|r| (r.row, r.acct)).collect();
    let lines = timeline(&all, &agent);
    let class = classes(&all, &agent);
    let ended: std::collections::BTreeSet<u64> = all.iter().filter(|r| r.1 == "pane" && r.0 < t0 && get(r.2, "end") == Some("1") && get(r.2, "agent") == Some(agent.as_str())).filter_map(|r| get(r.2, "sid")?.parse().ok()).collect();
    let mut text = String::new();
    let mut open = Vec::new();
    // a pane open at the start is born then, where the record has it
    for (sid, v) in &lines {
        let before = v.iter().take_while(|x| x.0 < t0).last();
        let later = v.iter().any(|x| x.0 >= t0 && x.0 <= t1);
        if let (Some((_, on)), true, false) = (before, later, ended.contains(sid)) {
            let c = class.get(sid).copied().unwrap_or("plain");
            text.push_str(&format!("{t0}\tpane\tagent={agent} sid={sid} acct=P{on} class={c}\n"));
            open.push(*sid);
        }
    }
    for &(t, kind, kv) in &all {
        let read = kind == "read" && get(kv, "agent") == Some(agent.as_str());
        if t < t0 || t > t1 || (read && !acct(kv).is_some_and(|a| kept.contains(&(t, a)))) {
            continue;
        }
        text.push_str(&format!("{t}\t{kind}\t{kv}\n"));
    }
    let script = trace::read(&text)?;
    let origin = script.origin;
    let rs: Vec<Reading> = rs.into_iter().filter(|r| r.row >= t0 && r.row <= t1).collect();
    let (_, breaks) = segments(&rs);
    let mut script = script;
    renewed_at(&mut script, &breaks, origin);
    let moves = moves(&lines, t0, t1, origin);
    let sets = breaks.iter().filter(|b| b.2 != Break::Renewal).map(|b| (b.0 - origin, b.1, 1.0 - b.3.week, KAPPA * (1.0 - b.3.fable))).collect();
    let mut probes: Vec<i64> = rs.iter().map(|r| (r.at - origin).max(0)).collect();
    probes.dedup();
    let before = super::before::before(&all, &agent, &open, &lines, t0, origin);
    Ok(Cut { script, origin, from: t0, to: t1, moves, sets, probes, readings: rs, breaks, dropped, agent, before })
}

/// Each renewal where the readings saw it: the moment a reading named
/// within the hour after it moves to it.
fn renewed_at(s: &mut Script, breaks: &[(i64, u8, Break, Reading)], origin: i64) {
    for b in breaks.iter().filter(|b| b.2 == Break::Renewal) {
        let at = b.0 - origin;
        let Some(a) = s.windowed.iter_mut().find(|a| a.id == b.1) else { continue };
        if let Some(r) = a.renew.iter_mut().filter(|r| (0..3600).contains(&(**r - at))).min_by_key(|r| **r - at) {
            *r = at;
        }
    }
}

/// Where a row of a pane names an account other than the one it was on.
fn moves(lines: &BTreeMap<u64, Vec<(i64, u8)>>, t0: i64, t1: i64, origin: i64) -> Vec<(i64, u64, u8)> {
    let mut out = Vec::new();
    for (sid, v) in lines {
        let mut on = v.iter().take_while(|x| x.0 < t0).last().map(|x| x.1);
        for &(t, a) in v.iter().filter(|x| x.0 >= t0 && x.0 <= t1) {
            if on.is_some_and(|o| o != a) {
                out.push((t - origin, *sid, a));
            }
            on = Some(a);
        }
    }
    marspot_sort::by_key(&mut out, |m| (m.0, m.1));
    out
}
