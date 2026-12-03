//! Replay: a collected trace (`unix\tkind\tk=v…` rows) as a script.
//!
//! The windowed agent is the one whose `use` rows count points.  Its
//! accounts start as their first reading after the trace's first hour
//! reads them (an `acct` row alone names an account full) and renew at
//! every renewal moment their readings name.  Each windowed pane is born
//! on the account of its first `pane` row, or, where no row names one
//! (generated lines), on account 0, which the run places at birth, and ends
//! at its `end=1` row; its five-minute `use` cells are its turns, cut
//! where a `turn state=rest` row says it rested; after a `boundary` row
//! with `user=1` or `focus=1` it is attended until the next one says
//! otherwise, and through every hour an `attend` row names.  Its `turn`
//! rows are the shell's own resting and busy: where a pane has them it
//! rests as they say, not between its cells.  A `helper` row that
//! starts one marks its pane a helper, on Fable when its model is.  `switch_cost` rows are the rewrite
//! samples.  Where a pane sits afterwards is the policy's, so `move`
//! rows are not read.  A reset is where the account's readings show one
//! (a share used falling with no renewal to explain it,
//! `calibrate::readings`), on that account and of that kind, at the
//! first reading after it; a policy is told none of them, nor their
//! rate (`Script::resets_per_day`).  Use on a credited account is recorded in tokens, with no price,
//! so panes on credited accounts are left out.

use std::collections::BTreeMap;

use super::acct::KAPPA;
use super::calibrate::readings::{Break, readings, segments};
use super::script::{Quota, Reset, ResetKind, WindowInit, PaneScript, Script, Turn};
use crate::sched::switch_cost::Sample;

const CELL_S: i64 = 300;
/// Renewal moments this close are one renewal.
const RENEW_SLACK_S: i64 = 60;

#[derive(Default)]
struct PaneRows {
    born: Option<(i64, u8, bool)>,
    end: Option<i64>,
    cells: BTreeMap<i64, [f64; 2]>,
    rests: Vec<i64>,
    attend: Vec<(i64, bool)>,
    /// Hours someone was at it, by their first second.
    hours_at: Vec<i64>,
    ctx: Option<u64>,
    desk: Vec<(i64, [bool; 4])>,
    /// Each `turn` row: when, and whether the pane went to rest.
    states: Vec<(i64, bool)>,
    /// Started as a helper; with Fable as its model.
    helper: Option<bool>,
}

/// The value of key `k` in a row's `k=v` words.
pub fn get<'a>(kv: &'a str, k: &str) -> Option<&'a str> {
    kv.split(' ').find_map(|w| w.strip_prefix(k)?.strip_prefix('='))
}

/// The account a row names (`acct=P<n>`).
pub fn acct(kv: &str) -> Option<u8> {
    get(kv, "acct")?.strip_prefix('P')?.parse().ok()
}

/// The agent whose use is counted in points.
pub fn points_agent<'a>(rows: &[(i64, &str, &'a str)]) -> Option<&'a str> {
    rows.iter().find(|r| r.1 == "use" && get(r.2, "pts").is_some()).and_then(|r| get(r.2, "agent"))
}

/// A trace's rows: unix second, kind, the `k=v` words.
pub fn rows(text: &str) -> Vec<(i64, &str, &str)> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.splitn(3, '\t');
            Some((it.next()?.parse().ok()?, it.next()?, it.next().unwrap_or("")))
        })
        .collect()
}

/// The script of `text`, its times from the trace's first whole hour.
pub fn read(text: &str) -> Result<Script, String> {
    let rows = rows(text);
    let first = rows.iter().map(|r| r.0).min().ok_or("an empty trace")?;
    let last = rows.iter().map(|r| r.0).max().unwrap_or(first);
    let start = first - first.rem_euclid(3600);
    let agent = points_agent(&rows).ok_or("no use counted in points")?;
    let Folded { reads, panes, samples } = fold(&rows, start, agent);
    let end = last + CELL_S - start;
    let windowed = reads
        .into_iter()
        .map(|(id, (wv, mut renew))| {
            renew.sort_unstable();
            let (w, v) = wv.unwrap_or((1.0, KAPPA));
            WindowInit { id, w, v, renew: renew.into_iter().map(|r| r - start).collect() }
        })
        .collect::<Vec<_>>();
    let mut hours = vec![[0.0f64; 2]; (end / 3600 + 1) as usize];
    let mut out = Vec::new();
    let mut desks = BTreeMap::new();
    let mut states = BTreeMap::new();
    let mut helpers = std::collections::BTreeSet::new();
    for (sid, p) in panes {
        // a pane no row places (generated lines) is placed by the run at birth
        let Some((born, on, fable_main)) = p.born else { continue };
        // a helper's model is the one it was started with
        let fable_main = fable_main || p.helper == Some(true);
        if p.helper.is_some() {
            helpers.insert(sid);
        }
        if on != 0 && !windowed.iter().any(|a| a.id == on) {
            continue;
        }
        let turns = turns(&p, start);
        desks.insert(sid, p.desk.iter().map(|(t, d)| (t - start, *d)).collect());
        if !p.states.is_empty() {
            states.insert(sid, p.states.iter().map(|(t, r)| (t - start, *r)).collect());
        }
        for t in &turns {
            let h = (t.at / 3600) as usize;
            let share = (t.until - t.at) as f64 / 3600.0;
            hours[h][0] += t.rate[0] * share;
            hours[h][1] += t.rate[1] * share;
        }
        let pend = p.end.map_or(end, |e| (e - start).max(turns.last().map_or(0, |t| t.until)));
        out.push(PaneScript { sid, quota: Quota::Window, on, fable_main, born: (born - start).min(turns.first().map_or(i64::MAX, |t| t.at)), end: pend.min(end), ctx: p.ctx.unwrap_or(200_000), ctx_per_week: 1e7, turns });
    }
    let resets = resets(&rows, agent, start, &windowed);
    let s = Script { end, windowed, credited: Vec::new(), panes: out, resets, resets_per_day: [0.0; 2], samples, hours, origin: start, desks, states, helpers };
    s.check()?;
    Ok(s)
}

/// The resets the windowed agent's readings show on the accounts the
/// run has, by time from `start`.
fn resets(rows: &[(i64, &str, &str)], agent: &str, start: i64, windowed: &[WindowInit]) -> Vec<Reset> {
    let (rs, _) = readings(rows, agent);
    let (_, breaks) = segments(&rs);
    breaks
        .into_iter()
        .filter(|b| b.0 > start && windowed.iter().any(|a| a.id == b.1))
        .filter_map(|(at, acct, kind, _)| {
            let kind = match kind {
                Break::ResetFull => ResetKind::Full,
                Break::ResetWindow => ResetKind::Window,
                Break::Renewal | Break::FableRenewal => return None,
            };
            Some(Reset { acct, kind, at: at - start })
        })
        .collect()
}

/// What the rows say, by account and by pane.
#[derive(Default)]
struct Folded {
    /// Per account: its first week and window, its renewals.
    reads: BTreeMap<u8, (Option<(f64, f64)>, Vec<i64>)>,
    panes: BTreeMap<u64, PaneRows>,
    samples: Vec<Sample>,
}

fn fold(rows: &[(i64, &str, &str)], start: i64, agent: &str) -> Folded {
    let mut f = Folded::default();
    for &(t, kind, kv) in rows {
        if kind == "switch_cost" {
            let detail = kv.split_once(' ').map_or(kv, |x| x.1);
            f.samples.extend(Sample::parse(t, detail));
        } else if get(kv, "agent") == Some(agent) {
            f.row(t, kind, kv, start);
        }
    }
    f
}

impl Folded {
    /// One row of the windowed agent.
    fn row(&mut self, t: i64, kind: &str, kv: &str, start: i64) {
        match kind {
            "acct" => {
                if let Some(id) = acct(kv) {
                    renewal(self.reads.entry(id).or_default(), kv, start);
                }
            }
            // the feed's own rows read one window each and name accounts no
            // pane can be on: an account they alone name is not a full one
            "read" if get(kv, "src").is_none() => {
                if let Some(id) = acct(kv) {
                    reading(self.reads.entry(id).or_default(), kv, start);
                }
            }
            "helper" if get(kv, "state") == Some("started") => {
                if let Some(id) = get(kv, "id").and_then(|x| x.parse::<u64>().ok()) {
                    self.panes.entry(id).or_default().helper = Some(get(kv, "model").is_some_and(|m| m.contains("fable")));
                }
            }
            "read" => {}
            _ => {
                // pane 0 is no pane: an account's row, or a helper placed
                if let Some(sid) = get(kv, "sid").and_then(|x| x.parse::<u64>().ok()).filter(|s| *s != 0) {
                    pane_row(self.panes.entry(sid).or_default(), t, kind, kv);
                }
            }
        }
    }
}

/// One row of a pane of the windowed agent.
fn pane_row(p: &mut PaneRows, t: i64, kind: &str, kv: &str) {
    match kind {
        "attend" => p.hours_at.extend(get(kv, "hour").and_then(|x| x.parse::<i64>().ok())),
        "pane" if get(kv, "end") == Some("1") => p.end = Some(t),
        // bound again after an end (the shell started anew): it lives on
        "pane" if p.born.is_some() => p.end = None,
        "pane" => p.born = Some((t, acct(kv).unwrap_or(0), get(kv, "class") == Some("fable"))),
        "use" => cell(p, t, kv),
        "turn" => {
            let rest = get(kv, "state") == Some("rest");
            if rest {
                p.rests.push(t);
            }
            p.states.push((t, rest));
        }
        "boundary" => {
            let held = |k: &str| get(kv, k) != Some("0");
            p.desk.push((t, [held("child"), held("timer"), get(kv, "helpers") == Some("1"), get(kv, "focus") == Some("1")]));
            p.attend.push((t, get(kv, "user") == Some("1") || get(kv, "focus") == Some("1")));
            if p.ctx.is_none() {
                p.ctx = get(kv, "tokens").and_then(|x| x.parse().ok());
            }
        }
        _ => {}
    }
}

/// An account's first week and window left, and each renewal it names.
/// A reading's `week` and `fable` are the shares used.
fn reading(e: &mut (Option<(f64, f64)>, Vec<i64>), kv: &str, start: i64) {
    let (w, f) = (get(kv, "week").and_then(|x| x.parse::<f64>().ok()), get(kv, "fable").and_then(|x| x.parse::<f64>().ok()));
    if e.0.is_none()
        && let (Some(w), Some(f)) = (w, f)
    {
        e.0 = Some((1.0 - w, KAPPA * (1.0 - f)));
    }
    renewal(e, kv, start);
}

/// The renewal moment a row names; readings name one moment a second
/// apart at times, which is one renewal.
fn renewal(e: &mut (Option<(f64, f64)>, Vec<i64>), kv: &str, start: i64) {
    if let Some(r) = get(kv, "week_renews").and_then(|x| x.parse::<i64>().ok())
        && r > start
        && !e.1.iter().any(|x| (x - r).abs() <= RENEW_SLACK_S)
    {
        e.1.push(r);
    }
}

/// A five-minute use cell, points into weeks an hour.
fn cell(p: &mut PaneRows, t: i64, kv: &str) {
    let Some(pts) = get(kv, "pts").and_then(|x| x.parse::<f64>().ok()) else { return };
    if p.born.is_none()
        && let Some(id) = acct(kv)
    {
        p.born = Some((t, id, false));
    }
    let c = usize::from(get(kv, "class") != Some("fable"));
    p.cells.entry(t - t.rem_euclid(CELL_S)).or_insert([0.0; 2])[c] += pts / 100.0 * 3600.0 / CELL_S as f64;
}

/// A pane's cells as turns, cut at its rests, attended as its last
/// boundary row said.
fn turns(p: &PaneRows, start: i64) -> Vec<Turn> {
    let at_desk = |t: i64| p.hours_at.contains(&(t - t.rem_euclid(3600)));
    let attended = |t: i64| at_desk(t) || p.attend.iter().rev().find(|(at, _)| *at <= t).is_some_and(|x| x.1);
    let mut out: Vec<Turn> = Vec::new();
    for (&c, &rate) in &p.cells {
        let mut cuts: Vec<i64> = p.rests.iter().copied().filter(|r| *r > c && *r < c + CELL_S).collect();
        cuts.sort_unstable();
        cuts.dedup();
        let mut a = c;
        for b in cuts.into_iter().chain([c + CELL_S]) {
            let rest = out.last().is_some_and(|l: &Turn| l.until == a - start) && (a != c || p.rests.contains(&c));
            out.push(Turn { at: a - start, until: b - start, rate, attended: attended(a), rest });
            a = b;
        }
    }
    out
}
