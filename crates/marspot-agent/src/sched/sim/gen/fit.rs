//! The load model fitted from a trace, by project.  Every number comes
//! from the trace at run time; nothing here is a recorded value.

use std::collections::BTreeMap;

use super::line::{Rec, records};
use super::panes::{HOUR, Pane, SNAPSHOT, busy_hours, panes};
use super::life::Lives;
use super::sample::{Empirical, HOURS_OF_WEEK, Rates, hour_of_week};

/// How a group's panes use their accounts in a busy hour.
#[derive(Clone, Debug, PartialEq)]
pub enum Usage {
    /// Points per busy hour by the pane's class (`[fable, other]`: the
    /// class its pane line names, else Fable when its Fable share φ is
    /// at least a half), φ per pane of each class, and the share of
    /// panes that are Fable panes, `None` when no pane's class is known
    /// (none named one and none used anything).  A Fable pane's φ is
    /// often well under one: its helpers and subagents run on other
    /// models.
    Points { rate: [Empirical; 2], phi: [Empirical; 2], fable_panes: Option<f64> },
    /// An agent metered in tokens: whole busy hours of `[in, cached, out]` tokens.
    Tokens { hours: Vec<[f64; 3]> },
}

/// Panes of one agent and one project.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub agent: String,
    /// The project number, `-` for panes whose project the trace lacks.
    pub proj: String,
    /// Panes open when the trace starts, and how long each stayed open
    /// after it (none: still open at the end).
    pub initial_left: Vec<Option<f64>>,
    /// New panes per hour, by hour of the week.
    pub births: Rates,
    /// Pane lifetimes, the panes still open at the end counted as
    /// lower bounds; a group with no pane ended takes its agent's.  An
    /// initial pane and its seat's successors draw from these.
    pub lives: Lives,
    /// The lifetimes of the panes born inside the trace alone, which
    /// births draw from.  The initial panes' long lives belong to the
    /// seats, which keep them open for the whole run already; drawn by
    /// births too, they kept a share of every birth open for days.
    pub birth_lives: Lives,
    pub turns: Empirical,
    pub rests: Empirical,
    pub usage: Usage,
    /// Busy hours seen, the weight of the group's own rates.
    pub busy_hours: f64,
    /// Context tokens gained per busy hour, and the lengths a compaction
    /// started from and left.
    pub ctx_growth: Empirical,
    pub compact_before: Empirical,
    pub compact_after: Empirical,
    /// Chance someone is at an open pane, by hour of the day (local).
    pub attend: [f64; 24],
    /// Helpers started per busy hour, their lifetimes, and their
    /// `(agent, model)`.
    pub helper_rate: f64,
    pub helper_lives: Empirical,
    pub helper_models: Vec<(String, String)>,
}

/// An account as the trace starts: its renewal times and first reading.
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub agent: String,
    pub acct: String,
    pub week_renews: i64,
    pub fable_renews: i64,
    pub week: Option<f64>,
    pub fable: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fit {
    pub start: i64,
    pub end: i64,
    pub groups: Vec<Group>,
    pub accounts: Vec<Account>,
    /// Weekly growth of all use, `g`: a world's parameter; the trace is
    /// too short to fit it.
    pub growth: f64,
    /// Whether attendance came from `attend` lines (else from the
    /// `boundary` lines' `user` flag).
    pub attend_lines: bool,
    /// Resets granted a fleet day, `[full, window]` (`resets`).
    pub resets: [f64; 2],
}

/// The span of a trace's pane lines: first and last `pane`, `turn` or
/// `use` line.
pub fn span(recs: &[Rec<'_>]) -> Option<(i64, i64)> {
    let mut it = recs.iter().filter(|r| matches!(r.kind, "pane" | "turn" | "use")).map(|r| r.at);
    let first = it.next()?;
    Some((first, it.next_back().unwrap_or(first)))
}

pub fn fit(text: &str) -> Option<Fit> {
    let recs = records(text);
    let (start, end) = span(&recs)?;
    let all = panes(&recs);
    let attend_lines = all.values().any(|p| !p.attend.is_empty());
    let mut by_group: BTreeMap<(String, String), Vec<&Pane>> = BTreeMap::new();
    for p in all.values() {
        by_group.entry((p.agent.clone(), p.proj.clone().unwrap_or_else(|| "-".into()))).or_default().push(p);
    }
    let mut groups: Vec<Group> = by_group.iter().map(|((agent, proj), ps)| group(agent.clone(), proj.clone(), ps, (start, end), attend_lines)).collect();
    for g in groups.iter_mut().filter(|g| g.lives.ended() == 0) {
        let all: Vec<(f64, bool)> = by_group.iter().filter(|(k, _)| k.0 == g.agent).flat_map(|(_, ps)| lives(ps, start, end)).collect();
        g.lives = Lives::fit(&all);
    }
    for g in groups.iter_mut().filter(|g| g.birth_lives.ended() == 0) {
        let born: Vec<(f64, bool)> = by_group.iter().filter(|(k, _)| k.0 == g.agent).flat_map(|(_, ps)| lives(&born_in(ps, start), start, end)).collect();
        g.birth_lives = Lives::fit(&born);
    }
    super::fit_more::helpers(&recs, &all, &mut groups);
    let resets = super::resets::rates(text);
    Some(Fit { start, end, groups, accounts: super::fit_more::accounts(&recs), growth: 0.0, attend_lines, resets })
}

/// The panes of `ps` born inside a trace that starts at `start`.
fn born_in<'a>(ps: &[&'a Pane], start: i64) -> Vec<&'a Pane> {
    ps.iter().filter(|p| p.first > start + SNAPSHOT).copied().collect()
}

fn group(agent: String, proj: String, ps: &[&Pane], (start, end): (i64, i64), attend_lines: bool) -> Group {
    let born = |p: &&&Pane| p.first > start + SNAPSHOT;
    let initial_left = ps.iter().filter(|p| !born(p)).map(|p| p.ended(end).map(|e| (e - start) as f64)).collect();
    let mut events = [0.0; HOURS_OF_WEEK];
    for p in ps.iter().filter(born) {
        events[hour_of_week(p.first)] += 1.0;
    }
    let busy: Vec<(Option<bool>, Vec<[f64; 3]>)> = ps.iter().map(|p| (p.fable, busy_hours(p))).collect();
    let usage = usage(ps.iter().any(|p| p.points), &busy);
    let (growth, before, after) = super::fit_more::context(ps);
    Group {
        initial_left,
        births: Rates::fit(&events, &watched(start, end)),
        lives: Lives::fit(&lives(ps, start, end)),
        birth_lives: Lives::fit(&lives(&born_in(ps, start), start, end)),
        turns: Empirical::new(ps.iter().flat_map(|p| p.turns.iter().map(|(a, b)| (b - a) as f64)).collect()),
        rests: Empirical::new(ps.iter().flat_map(|p| p.rests.iter().copied()).collect()),
        usage,
        busy_hours: busy.iter().map(|b| b.1.len()).sum::<usize>() as f64,
        ctx_growth: growth,
        compact_before: before,
        compact_after: after,
        attend: super::fit_more::attend(ps, end, attend_lines),
        helper_rate: 0.0,
        helper_lives: Empirical::default(),
        helper_models: Vec::new(),
        agent,
        proj,
    }
}

/// Each pane's time seen and whether it ended: from its birth, or from
/// the trace's start for a pane already open then.
fn lives(ps: &[&Pane], start: i64, end: i64) -> Vec<(f64, bool)> {
    ps.iter()
        .map(|p| {
            let from = if p.first > start + SNAPSHOT { p.first } else { start };
            match p.ended(end) {
                Some(e) => ((e - from) as f64, true),
                None => ((end - from) as f64, false),
            }
        })
        .collect()
}

/// Hours of each hour of the week inside [start, end).
pub fn watched(start: i64, end: i64) -> [f64; HOURS_OF_WEEK] {
    let mut w = [0.0; HOURS_OF_WEEK];
    let mut t = start;
    while t < end {
        let next = (t - t.rem_euclid(HOUR) + HOUR).min(end);
        w[hour_of_week(t)] += (next - t) as f64 / HOUR as f64;
        t = next;
    }
    w
}

fn usage(points: bool, busy: &[(Option<bool>, Vec<[f64; 3]>)]) -> Usage {
    if !points {
        return Usage::Tokens { hours: busy.iter().flat_map(|b| b.1.iter().copied()).collect() };
    }
    let (mut rate, mut phi) = ([Vec::new(), Vec::new()], [Vec::new(), Vec::new()]);
    let mut known = [0usize; 2];
    for (fable, hours) in busy {
        let (f, o) = hours.iter().fold((0.0, 0.0), |a, h| (a.0 + h[0], a.1 + h[1]));
        // a pane that used nothing still had its busy hours
        if f + o <= 0.0 {
            rate[usize::from(*fable != Some(true))].extend(hours.iter().map(|_| 0.0));
            if let Some(x) = fable {
                known[usize::from(!x)] += 1;
            }
            continue;
        }
        let share = f / (f + o);
        let class = usize::from(!fable.unwrap_or(share >= 0.5));
        known[class] += 1;
        phi[class].push(share);
        rate[class].extend(hours.iter().map(|h| h[0] + h[1]));
    }
    let n = known[0] + known[1];
    let fable_panes = (n > 0).then(|| known[0] as f64 / n as f64);
    Usage::Points { rate: rate.map(Empirical::new), phi: phi.map(Empirical::new), fable_panes }
}
