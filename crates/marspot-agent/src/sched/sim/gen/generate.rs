//! A world's load for a run: the accounts as the run starts and their
//! renewals, the panes open at the start, and the panes born after it,
//! as trace lines sorted by time.

use super::emit::{Run, Spawn, WEEK};
use super::fit::{Fit, Group, Usage};
use super::line::Out;
use super::rng::Stream;
use crate::sched::sim::world::{Source, World};

const STEP: i64 = 300;
const DAY: i64 = 86_400;
/// Pane numbers of group `k` start at `SID_BASE + k * SID_GROUP`.
const SID_BASE: u64 = 1_000_000;
const SID_GROUP: u64 = 100_000;

/// `weeks` of `world` from the fit's start.
pub fn generate(fit: &Fit, world: &World, seed: u64, weeks: u32) -> Vec<(i64, String)> {
    generate_span(fit, world, seed, fit.start, fit.start + i64::from(weeks) * WEEK)
}

/// `world` over [start, end).
pub fn generate_span(fit: &Fit, world: &World, seed: u64, start: i64, end: i64) -> Vec<(i64, String)> {
    if world.source == Source::OldLoop {
        return Vec::new();
    }
    let mut run = Run { load: &world.load, growth: world.load.growth.unwrap_or(fit.growth), start, end, out: Vec::new() };
    accounts(fit, &mut run);
    for (k, g) in fit.groups.iter().enumerate() {
        spawn(&mut run, g, world.name, seed, SID_BASE + k as u64 * SID_GROUP, start, (fit.end - fit.start) as f64);
    }
    if let (Some(day), Some(g)) = (world.load.new_project_day, median_group(fit)) {
        let g = Group { proj: "new".into(), ..g.clone() };
        let from = start + i64::from(day) * DAY;
        spawn(&mut run, &g, world.name, seed, SID_BASE + fit.groups.len() as u64 * SID_GROUP, from, (fit.end - fit.start) as f64);
    }
    let mut out = run.out;
    marspot_sort::by_key(&mut out, |l| l.0);
    out
}

/// A group's panes: those open at `from`, then those born after it.
fn spawn(run: &mut Run<'_>, g: &Group, world: &str, seed: u64, sid0: u64, from: i64, seen: f64) {
    let span = (run.end - from) as f64;
    let name = |what: &str, k: usize| format!("pane/{}/{}/{what}{k}", g.agent, g.proj);
    for (k, left) in g.initial_left.iter().enumerate() {
        let mut s = Stream::new(world, seed, &name("i", k));
        let attend = Stream::new(world, seed, &format!("attend/{}", name("i", k)));
        // still open when the trace ended: a life longer than what was seen
        let life = left.or_else(|| g.lives.draw_beyond(seen, &mut s)).unwrap_or(span + 1.0);
        run.pane(g, &mut s, &mut Spawn { sid: sid0 + k as u64, born: from, life, initial: true, attend });
    }
    let mut births = Stream::new(world, seed, &format!("births/{}/{}", g.agent, g.proj));
    let mut k = 0;
    let mut t = from;
    while t < run.end {
        if births.chance(g.births.at(t), STEP as f64) {
            let born = t + (births.uniform() * STEP as f64) as i64;
            let mut s = Stream::new(world, seed, &name("b", k));
            let attend = Stream::new(world, seed, &format!("attend/{}", name("b", k)));
            let life = g.lives.draw(&mut s).unwrap_or(span + 1.0);
            let sid = sid0 + (g.initial_left.len() + k) as u64;
            k += 1;
            if born < run.end && sid < sid0 + SID_GROUP {
                run.pane(g, &mut s, &mut Spawn { sid, born, life, initial: false, attend });
            }
        }
        t += STEP;
    }
}

/// Each account's first renewal times and reading at the start, and its
/// renewals after, a week apart.
fn accounts(fit: &Fit, run: &mut Run<'_>) {
    let mut all = fit.accounts.clone();
    let windowed: Vec<usize> = (0..all.len()).filter(|k| all[*k].fable.is_some()).collect();
    if let (true, [a, b, ..]) = (run.load.twins, windowed.as_slice()) {
        all[*b] = super::fit::Account { acct: all[*b].acct.clone(), ..all[*a].clone() };
    }
    for a in &all {
        let first = |r: i64| r - (r - run.start).div_euclid(WEEK) * WEEK;
        let (w, f) = (first(a.week_renews), first(a.fable_renews));
        let o = Out::new(run.start, "acct").kv("agent", &a.agent).kv("acct", &a.acct);
        run.out.push(o.kv("week_renews", w).kv("fable_renews", f).done());
        if let (Some(week), Some(fable)) = (a.week, a.fable) {
            let o = Out::new(run.start, "read").kv("agent", &a.agent).kv("sid", 0).kv("acct", &a.acct).kv("week", week).kv("fable", fable);
            run.out.push(o.kv("week_renews", w).kv("fable_renews", f).done());
        }
        for (kind, mut r) in [("week", w), ("fable", f)] {
            while r < run.end {
                run.out.push(Out::new(r, "renew").kv("agent", &a.agent).kv("acct", &a.acct).kv("kind", kind).kv("seen_at", r).done());
                r += WEEK;
            }
        }
    }
}

/// The points-metered project whose busy-hour points have the median mean.
pub fn median_group(fit: &Fit) -> Option<&Group> {
    let mut v: Vec<(f64, &Group)> = fit
        .groups
        .iter()
        .filter_map(|g| match &g.usage {
            Usage::Points { rate, .. } => {
                let all: Vec<f64> = rate.iter().flat_map(|r| r.values().iter().copied()).collect();
                (!all.is_empty()).then(|| (all.iter().sum::<f64>() / all.len() as f64, g))
            }
            Usage::Tokens { .. } => None,
        })
        .collect();
    marspot_sort::by(&mut v, |a, b| a.0.total_cmp(&b.0));
    v.get(v.len() / 2).map(|x| x.1)
}
