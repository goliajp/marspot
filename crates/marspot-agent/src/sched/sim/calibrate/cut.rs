//! A trace cut to the span its readings cover, as a script with what a
//! calibration run needs besides: where the record moved each pane,
//! the accounts after each reset, the reading moments.
//!
//! The run starts at the first reading (or `from`, if later), each
//! account as that reading says.  A pane open then is born at that
//! moment on the account the record has it on, resting or busy and held
//! at the desk as its last rows before it said; after it, wherever a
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
    /// Each pane's binding after the shell started anew (it let go of
    /// every pane at once): when, pane.
    pub rebinds: Vec<(i64, u64)>,
    /// Of `moves`, those no `move` row made: a pane bound again where it
    /// was not when the shell started anew, a person's own move.
    pub external: Vec<(i64, u64, u8)>,
    /// Each account after a reset, simulated seconds: when, account,
    /// week and window left (weeks).
    pub sets: Vec<(i64, u8, f64, f64)>,
    /// Reading moments, simulated seconds, ascending.
    pub probes: Vec<i64>,
    /// When the shell's feed brought the readings: the row's moment and
    /// the moment measured, simulated seconds, ascending.
    pub feeds: Vec<(i64, i64)>,
    pub readings: Vec<Reading>,
    pub breaks: Vec<(i64, u8, Break, Reading)>,
    /// Reading rows that repeated one.
    pub dropped: usize,
    /// Rows the shell's event log kept out of the span's days.
    pub gaps: Vec<super::gaps::Gap>,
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

/// Pane `sid`'s last row of `kind` before `t0`.
fn last_before<'a>(all: &[(i64, &str, &'a str)], agent: &str, sid: u64, kind: &str, t0: i64) -> Option<&'a str> {
    let sid = sid.to_string();
    all.iter().rev().filter(|r| r.0 < t0 && r.1 == kind && get(r.2, "agent") == Some(agent) && get(r.2, "sid") == Some(sid.as_str())).map(|r| r.2).next()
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
            // and resting or busy, held at the desk or not, as its last rows said
            for kind in ["turn", "boundary"] {
                if let Some(r) = last_before(&all, &agent, *sid, kind, t0) {
                    text.push_str(&format!("{t0}\t{kind}\t{r}\n"));
                }
            }
            let id = sid.to_string();
            if let Some(r) = all.iter().rev().find(|r| r.0 < t0 && r.1 == "helper" && get(r.2, "id") == Some(id.as_str()) && get(r.2, "state") == Some("started")) {
                text.push_str(&format!("{t0}\thelper\t{}\n", r.2));
            }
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
    // the account after a reset is the reading after it (`sets`), not a
    // fresh grant; what a policy counts on is `resets_per_day` either way
    script.resets.clear();
    renewed_at(&mut script, &breaks, origin);
    let moves = moves(&lines, t0, t1, origin);
    let external = external(&all, &agent, &moves, origin);
    let rebinds = rebinds(&all, &agent, (t0, t1), origin);
    let sets = breaks.iter().filter(|b| b.2.reset()).map(|b| (b.0 - origin, b.1, 1.0 - b.3.week, KAPPA * (1.0 - b.3.fable))).collect();
    let mut probes: Vec<i64> = rs.iter().map(|r| (r.at - origin).max(0)).collect();
    probes.dedup();
    let mut feeds: Vec<(i64, i64)> = rs.iter().map(|r| ((r.row - origin).max(0), (r.at - origin).max(0))).collect();
    marspot_sort::all(&mut feeds);
    feeds.dedup_by_key(|f| f.0);
    let before = super::before::before(&all, &agent, &open, &lines, t0, origin);
    let gaps = super::gaps::gaps(&all, &agent, (t0, t1));
    Ok(Cut { script, origin, from: t0, to: t1, moves, external, rebinds, sets, probes, feeds, readings: rs, breaks, dropped, gaps, agent, before })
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

/// A row naming an account this close to a pane's `move` row is that move.
const MOVE_SLACK_S: i64 = 120;

/// Of `moves`, those with no `move` row of the pane close by.
fn external(all: &[(i64, &str, &str)], agent: &str, moves: &[(i64, u64, u8)], origin: i64) -> Vec<(i64, u64, u8)> {
    let mut rows: Vec<(u64, i64)> = all.iter().filter(|r| r.1 == "move" && get(r.2, "agent") == Some(agent)).filter_map(|r| Some((get(r.2, "sid")?.parse().ok()?, r.0 - origin))).collect();
    rows.sort_unstable();
    moves
        .iter()
        .filter(|m| {
            let i = rows.partition_point(|r| *r < (m.1, m.0 - MOVE_SLACK_S));
            rows.get(i).is_none_or(|r| r.0 != m.1 || r.1 > m.0 + MOVE_SLACK_S)
        })
        .copied()
        .collect()
}

/// Panes the shell lets go of in one second, at least: it started anew.
const RESTART_PANES: usize = 3;

/// Each pane's first binding after the shell started anew in [t0, t1],
/// simulated seconds.
fn rebinds(all: &[(i64, &str, &str)], agent: &str, (t0, t1): (i64, i64), origin: i64) -> Vec<(i64, u64)> {
    let pane = |r: &&(i64, &str, &str)| r.1 == "pane" && get(r.2, "agent") == Some(agent) && r.0 >= t0 && r.0 <= t1;
    let mut ends: BTreeMap<i64, Vec<u64>> = BTreeMap::new();
    for r in all.iter().filter(pane).filter(|r| get(r.2, "end") == Some("1")) {
        ends.entry(r.0).or_default().extend(get(r.2, "sid").and_then(|x| x.parse::<u64>().ok()));
    }
    let mut back = Vec::new();
    for (t, sids) in ends.into_iter().filter(|e| e.1.len() >= RESTART_PANES) {
        for sid in sids {
            let s = sid.to_string();
            if let Some(r) = all.iter().filter(pane).find(|r| r.0 > t && get(r.2, "end").is_none() && get(r.2, "sid") == Some(s.as_str())) {
                back.push((r.0 - origin, sid));
            }
        }
    }
    back.sort_unstable();
    back
}
