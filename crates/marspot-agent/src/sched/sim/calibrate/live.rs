//! What the shell's own event log says it read, for a run beside the
//! record: each decision it logged with the inputs it read, the Fable
//! window's worth those inputs carry, and each pane's use as its `used`
//! lines wrote it (when written, priced as the shell prices them), not
//! as the collector put it together afterwards.

use std::collections::BTreeMap;

use crate::prices;
use crate::quota::Class;
use crate::sched::sim::trace::get;
use crate::types::record::Tokens;

/// One line of the shell's log of `agent`: when, pane, kind, the
/// account column, the line after the fixed columns.
pub struct Line<'a> {
    pub at: i64,
    pub sid: u64,
    pub kind: &'a str,
    pub acct: &'a str,
    pub class: &'a str,
    pub detail: &'a str,
}

pub fn lines<'a>(events: &'a str, agent: &'a str) -> impl Iterator<Item = Line<'a>> + 'a {
    events.lines().filter_map(move |l| {
        let f: Vec<&str> = l.splitn(7, '\t').collect();
        if f.len() != 7 || f[1] != agent {
            return None;
        }
        Some(Line { at: f[0].parse().ok()?, sid: f[2].parse().ok()?, kind: f[3], acct: f[4], class: f[5], detail: f[6] })
    })
}

/// A logged decision of today's rule (`would_move`; leaving early is
/// chosen outside the rule): when, pane, the account it named, why, the
/// inputs line.
pub type Logged<'a> = (i64, u64, u8, &'a str, &'a str);

pub fn decisions<'a>(events: &'a str, agent: &'a str, (t0, t1): (i64, i64)) -> Vec<Logged<'a>> {
    lines(events, agent)
        .filter(|l| l.kind == "would_move" && (t0..=t1).contains(&l.at))
        .filter_map(|l| {
            let why = get(l.detail, "why")?;
            let to = get(l.detail, "to")?.strip_prefix('P')?.parse().ok()?;
            (why != "leave_early").then_some((l.at, l.sid, to, why, l.detail))
        })
        .collect()
}

/// The Fable window's worth each logged line read, from its moment on,
/// simulated seconds; a value is kept until the log names another.
pub fn kappas(events: &str, agent: &str, origin: i64) -> Vec<(i64, f64)> {
    let mut out: Vec<(i64, f64)> = Vec::new();
    for l in lines(events, agent) {
        let Some(k) = get(l.detail, "kappa").and_then(|v| v.parse::<f64>().ok()) else { continue };
        if out.last().is_none_or(|x| x.1 != k) {
            out.push((l.at - origin, k));
        }
    }
    out.sort_by_key(|x| x.0);
    out
}

/// Each pane's `used` lines: when written (simulated seconds), class,
/// weeks; ascending.
pub fn uses(events: &str, agent: &str, origin: i64) -> BTreeMap<u64, Vec<(i64, Class, f64)>> {
    let mut out: BTreeMap<u64, Vec<(i64, Class, f64)>> = BTreeMap::new();
    for l in lines(events, agent).filter(|l| l.kind == "used") {
        let Some(model) = get(l.detail, "model") else { continue };
        let n = |k: &str| get(l.detail, k).and_then(|v| v.parse::<u64>().ok());
        let (Some(input), Some(cache_5m), Some(cache_1h), Some(cache_read), Some(output)) = (n("in"), n("cc5m"), n("cc1h"), n("cr"), n("out")) else { continue };
        let t = Tokens { input, cache_5m, cache_1h, cache_read, output };
        let class = if prices::restricted(model) { Class::Restricted } else { Class::Plain };
        out.entry(l.sid).or_default().push((l.at - origin, class, prices::weeks(model, &t)));
    }
    out.values_mut().for_each(|v| v.sort_by_key(|x| x.0));
    out
}

/// A pane bound this soon after a placement on the same account is the
/// pane placed.
const PLACED_S: i64 = 10;

/// Each pane's class as the shell's lines report it, at each change,
/// simulated seconds.  The lines the shell writes in the second it binds
/// a pane carry the class from before its model was read; a new pane is
/// of the class it was placed as until a later line says otherwise.
pub fn classes(events: &str, agent: &str, origin: i64) -> BTreeMap<u64, Vec<(i64, Class)>> {
    let mut out: BTreeMap<u64, Vec<(i64, Class)>> = BTreeMap::new();
    let mut placed: Option<(i64, &str, Class)> = None;
    let mut bound: BTreeMap<u64, i64> = BTreeMap::new();
    for l in lines(events, agent) {
        let class = match l.detail.split(' ').find_map(|w| w.strip_prefix("class=")) {
            Some("restricted") if l.kind == "placed" => Class::Restricted,
            Some("plain") if l.kind == "placed" => Class::Plain,
            _ => match events_class(l.kind, l.at, l.sid, &bound) {
                Some(()) => class_word(l.class),
                None => continue,
            },
        };
        if l.kind == "placed" {
            placed = Some((l.at, l.acct, class));
            continue;
        }
        let v = out.entry(l.sid).or_default();
        if l.kind == "bound" {
            bound.insert(l.sid, l.at);
            if v.is_empty()
                && let Some((_, _, c)) = placed.filter(|p| l.at - p.0 <= PLACED_S && p.1 == l.acct)
            {
                v.push((l.at - origin, c));
                placed = None;
            }
            continue;
        }
        if v.last().is_none_or(|x| x.1 != class) {
            v.push((l.at - origin, class));
        }
    }
    // stable: lines of one second keep the log's order
    out.values_mut().for_each(|v| v.sort_by_key(|x| x.0));
    out
}

/// Whether a line's class column is the pane's class: not a used line's
/// (its model's), not one written in the second the pane was bound, not
/// the main thread's gate (the class its move was judged as).
fn events_class(kind: &str, at: i64, sid: u64, bound: &BTreeMap<u64, i64>) -> Option<()> {
    (!matches!(kind, "used" | "placed" | GATE) && sid != 0 && bound.get(&sid) != Some(&at)).then_some(())
}

/// The kind of the main thread's answer about a pane's resting move.
pub const GATE: &str = "gate";

/// The main thread's answers about panes' resting moves (`gate` lines:
/// the move, the veto, what it read of the pane): when, pane, the line
/// after the fixed columns; ascending.  Each stands until the next of
/// its pane.
pub fn gates<'a>(events: &'a str, agent: &'a str) -> Vec<(i64, u64, &'a str)> {
    let mut out: Vec<(i64, u64, &str)> = lines(events, agent).filter(|l| l.kind == GATE).map(|l| (l.at, l.sid, l.detail)).collect();
    out.sort_by_key(|x| x.0);
    out
}

fn class_word(w: &str) -> Class {
    if w == "fable" { Class::Restricted } else { Class::Plain }
}

/// When each pane was told it reached a limit (`refused` lines, and
/// `marked` ones: a pane refused Fable is marked as needing it),
/// simulated seconds, ascending.
pub fn refusals(events: &str, agent: &str, origin: i64) -> BTreeMap<u64, Vec<i64>> {
    let mut out: BTreeMap<u64, Vec<i64>> = BTreeMap::new();
    for l in lines(events, agent).filter(|l| matches!(l.kind, "refused" | "marked")) {
        let at = get(l.detail, "at").and_then(|v| v.parse::<i64>().ok()).unwrap_or(l.at);
        out.entry(l.sid).or_default().push(at - origin);
    }
    out.values_mut().for_each(|v| v.sort_unstable());
    out
}

/// When the shell bound each pane to an account (`gone`: let go of it,
/// a `bound` line naming no account), simulated seconds, ascending.
pub fn bound(events: &str, agent: &str, origin: i64, gone: bool) -> BTreeMap<u64, Vec<i64>> {
    let mut out: BTreeMap<u64, Vec<i64>> = BTreeMap::new();
    for l in lines(events, agent).filter(|l| l.kind == "bound" && (l.acct == "-") == gone) {
        out.entry(l.sid).or_default().push(l.at - origin);
    }
    out.values_mut().for_each(|v| v.sort_unstable());
    out
}

/// The shell lets go of this many panes in one second only when it
/// starts anew.
const RESTART_PANES: usize = 3;

/// When the shell started anew, simulated seconds, ascending.
pub fn restarts(events: &str, agent: &str, origin: i64) -> Vec<i64> {
    let mut by: BTreeMap<i64, usize> = BTreeMap::new();
    for l in lines(events, agent).filter(|l| l.kind == "bound" && l.acct == "-") {
        *by.entry(l.at - origin).or_default() += 1;
    }
    by.into_iter().filter(|x| x.1 >= RESTART_PANES).map(|x| x.0).collect()
}

/// When each pane was marked as needing Fable (`marked` lines, the
/// mark's own moment), simulated seconds, ascending.
pub fn marks(events: &str, agent: &str, origin: i64) -> BTreeMap<u64, Vec<i64>> {
    let mut out: BTreeMap<u64, Vec<i64>> = BTreeMap::new();
    for l in lines(events, agent).filter(|l| l.kind == "marked") {
        let at = get(l.detail, "at").and_then(|v| v.parse::<i64>().ok()).unwrap_or(l.at);
        out.entry(l.sid).or_default().push(at - origin);
    }
    out.values_mut().for_each(|v| {
        v.sort_unstable();
        v.dedup();
    });
    out
}

/// Each pane's context as the shell's lines read it (`tokens=`),
/// simulated seconds, ascending.
pub fn contexts(events: &str, agent: &str, origin: i64) -> BTreeMap<u64, Vec<(i64, u64)>> {
    let mut out: BTreeMap<u64, Vec<(i64, u64)>> = BTreeMap::new();
    for l in lines(events, agent).filter(|l| l.sid != 0) {
        if let Some(n) = get(l.detail, "tokens").and_then(|v| v.parse::<u64>().ok()) {
            out.entry(l.sid).or_default().push((l.at - origin, n));
        }
    }
    out.values_mut().for_each(|v| v.sort_by_key(|x| x.0));
    out
}
