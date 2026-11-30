//! Replay: a collected trace (`unix\tkind\tk=v…` rows) as a script.
//!
//! The windowed agent is the one whose `use` rows count points.  Its
//! accounts start as their first reading after the trace's first hour
//! reads them (an `acct` row alone names an account full) and renew at
//! every renewal moment their readings name.  Each windowed pane is born
//! on the account of its first `pane` row, or, where no row names one
//! (generated lines), on the accounts in turn by pane number, and ends
//! at its `end=1` row; its five-minute `use` cells are its turns, cut
//! where a `turn state=rest` row says it rested; after a `boundary` row
//! with `user=1` or `focus=1` it is attended until the next one says
//! otherwise, and through every hour an `attend` row names.  `switch_cost` rows are the rewrite
//! samples.  Where a pane sits afterwards is the policy's, so `move`
//! rows are not read.  Use on a credited account is recorded in tokens, with no price,
//! so panes on credited accounts are left out.

use std::collections::BTreeMap;

use super::acct::KAPPA;
use super::script::{Quota, WindowInit, PaneScript, Script, Turn};
use crate::sched::switch_cost::Sample;

const CELL_S: i64 = 300;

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
}

fn get<'a>(kv: &'a str, k: &str) -> Option<&'a str> {
    kv.split(' ').find_map(|w| w.strip_prefix(k)?.strip_prefix('='))
}

fn acct(kv: &str) -> Option<u8> {
    get(kv, "acct")?.strip_prefix('P')?.parse().ok()
}

/// The agent whose use is counted in points.
fn points_agent<'a>(rows: &[(i64, &str, &'a str)]) -> Option<&'a str> {
    rows.iter().find(|r| r.1 == "use" && get(r.2, "pts").is_some()).and_then(|r| get(r.2, "agent"))
}

/// The script of `text`, its times from the trace's first whole hour.
pub fn read(text: &str) -> Result<Script, String> {
    let rows: Vec<(i64, &str, &str)> = text
        .lines()
        .filter_map(|l| {
            let mut it = l.splitn(3, '\t');
            Some((it.next()?.parse().ok()?, it.next()?, it.next().unwrap_or("")))
        })
        .collect();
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
    let mut turn = 0;
    for (sid, p) in panes {
        let Some((born, mut on, fable_main)) = p.born else { continue };
        if on == 0 && !windowed.is_empty() {
            on = windowed[turn % windowed.len()].id;
            turn += 1;
        }
        if !windowed.iter().any(|a| a.id == on) {
            continue;
        }
        let turns = turns(&p, start);
        for t in &turns {
            let h = (t.at / 3600) as usize;
            let share = (t.until - t.at) as f64 / 3600.0;
            hours[h][0] += t.rate[0] * share;
            hours[h][1] += t.rate[1] * share;
        }
        let pend = p.end.map_or(end, |e| (e - start).max(turns.last().map_or(0, |t| t.until)));
        out.push(PaneScript { sid, quota: Quota::Window, on, fable_main, born: (born - start).min(turns.first().map_or(i64::MAX, |t| t.at)), end: pend.min(end), ctx: p.ctx.unwrap_or(200_000), ctx_per_week: 1e7, turns });
    }
    let s = Script { end, windowed, credited: Vec::new(), panes: out, resets: Vec::new(), samples, hours, origin: start };
    s.check()?;
    Ok(s)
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
    let (reads, panes, samples) = (&mut f.reads, &mut f.panes, &mut f.samples);
    for &(t, kind, kv) in rows {
        let windowed = get(kv, "agent") == Some(agent);
        let sid = || get(kv, "sid").and_then(|x| x.parse::<u64>().ok());
        match kind {
            "acct" if windowed => {
                if let Some(id) = acct(kv) {
                    renewal(reads.entry(id).or_default(), kv, start);
                }
            }
            "attend" if windowed => {
                if let (Some(sid), Some(h)) = (sid(), get(kv, "hour").and_then(|x| x.parse().ok())) {
                    panes.entry(sid).or_default().hours_at.push(h);
                }
            }
            "read" if windowed => {
                if let Some(id) = acct(kv) {
                    reading(reads.entry(id).or_default(), kv, start);
                }
            }
            "pane" if windowed => {
                let Some(sid) = sid() else { continue };
                let p = panes.entry(sid).or_default();
                if get(kv, "end") == Some("1") {
                    p.end = Some(t);
                } else if p.born.is_none() {
                    p.born = Some((t, acct(kv).unwrap_or(0), get(kv, "class") == Some("fable")));
                }
            }
            "use" if windowed => {
                if let Some(sid) = sid() {
                    cell(panes.entry(sid).or_default(), t, kv);
                }
            }
            "turn" if windowed && get(kv, "state") == Some("rest") => {
                if let Some(sid) = sid() {
                    panes.entry(sid).or_default().rests.push(t);
                }
            }
            "boundary" if windowed => {
                let Some(sid) = sid() else { continue };
                let p = panes.entry(sid).or_default();
                p.attend.push((t, get(kv, "user") == Some("1") || get(kv, "focus") == Some("1")));
                if p.ctx.is_none() {
                    p.ctx = get(kv, "tokens").and_then(|x| x.parse().ok());
                }
            }
            "switch_cost" => {
                let detail = kv.split_once(' ').map_or(kv, |x| x.1);
                samples.extend(Sample::parse(t, detail));
            }
            _ => {}
        }
    }
    f
}

/// An account's first week and window, and each renewal it names.
fn reading(e: &mut (Option<(f64, f64)>, Vec<i64>), kv: &str, start: i64) {
    let (w, f) = (get(kv, "week").and_then(|x| x.parse().ok()), get(kv, "fable").and_then(|x| x.parse::<f64>().ok()));
    if e.0.is_none()
        && let (Some(w), Some(f)) = (w, f)
    {
        e.0 = Some((w, KAPPA * f));
    }
    renewal(e, kv, start);
}

/// The renewal moment a row names.
fn renewal(e: &mut (Option<(f64, f64)>, Vec<i64>), kv: &str, start: i64) {
    if let Some(r) = get(kv, "week_renews").and_then(|x| x.parse::<i64>().ok())
        && r > start
        && !e.1.contains(&r)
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
