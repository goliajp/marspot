//! The parts of the fit that are not a pane's own lines: context growth
//! and compaction, attendance, helpers, and the accounts.

use std::collections::BTreeMap;

use super::fit::{Account, Group};
use super::line::Rec;
use super::panes::{HOUR, Pane, busy_between, hour_of};
use super::sample::Empirical;

/// A stretch of fewer busy hours than this says nothing of growth.
const GROWTH_MIN_HOURS: f64 = 0.05;

/// Context tokens gained per busy hour between one compaction and the
/// next, and every compaction's before and after.
pub fn context(ps: &[&Pane]) -> (Empirical, Empirical, Empirical) {
    let (mut growth, mut before, mut after) = (Vec::new(), Vec::new(), Vec::new());
    for p in ps {
        for w in p.compacted.windows(2) {
            let busy = busy_between(p, w[0].0, w[1].0) / HOUR as f64;
            if busy >= GROWTH_MIN_HOURS && w[1].1 > w[0].2 {
                growth.push((w[1].1 - w[0].2) / busy);
            }
        }
        before.extend(p.compacted.iter().map(|c| c.1));
        after.extend(p.compacted.iter().map(|c| c.2));
    }
    (Empirical::new(growth), Empirical::new(before), Empirical::new(after))
}

/// The hour of the day of an hour start, local time.
pub fn hour_of_day(at: i64) -> usize {
    super::sample::hour_of_week(at) % 24
}

/// Per hour of the day: hours someone was at a pane over hours the
/// panes were open.
pub fn attend(ps: &[&Pane], end: i64, lines: bool) -> [f64; 24] {
    let (mut yes, mut open) = ([0.0; 24], [0.0; 24]);
    for p in ps {
        let last = p.ended(end).unwrap_or(end);
        let mut seen: Vec<i64> = if lines { p.attend.clone() } else { p.user.clone() };
        seen.sort_unstable();
        seen.dedup();
        let mut h = hour_of(p.first);
        while h <= last {
            open[hour_of_day(h)] += 1.0;
            yes[hour_of_day(h)] += f64::from(u8::from(seen.binary_search(&h).is_ok()));
            h += HOUR;
        }
    }
    std::array::from_fn(|k| if open[k] > 0.0 { yes[k] / open[k] } else { 0.0 })
}

/// Helper starts, lifetimes and models, put on the group of the pane
/// that started them (a helper's helper on its root pane's).  A start
/// whose pane the trace lacks counts at the fleet's rate.
pub fn helpers(recs: &[Rec<'_>], panes: &BTreeMap<(String, String), Pane>, groups: &mut [Group]) {
    let group_of: BTreeMap<&str, usize> = panes
        .values()
        .filter_map(|p| {
            let proj = p.proj.as_deref().unwrap_or("-");
            Some((p.sid.as_str(), groups.iter().position(|g| g.agent == p.agent && g.proj == proj)?))
        })
        .collect();
    let mut parent: BTreeMap<&str, &str> = BTreeMap::new();
    let (mut started, mut lives) = (BTreeMap::new(), Vec::new());
    let mut per: Vec<(f64, Vec<f64>, Vec<(String, String)>)> = vec![(0.0, Vec::new(), Vec::new()); groups.len() + 1];
    for r in recs.iter().filter(|r| r.kind == "helper") {
        let Some(id) = r.get("id") else { continue };
        match r.get("state") {
            Some("started") => {
                let mut root = r.get("parent").unwrap_or("-");
                while let Some(up) = parent.get(root).copied() {
                    root = up;
                }
                parent.insert(id, root);
                let g = group_of.get(root).copied().unwrap_or(groups.len());
                per[g].0 += 1.0;
                per[g].2.push((r.get("agent").unwrap_or("-").to_string(), r.get("model").unwrap_or("-").to_string()));
                started.insert(id, (r.at, g));
            }
            Some("stopped") => {
                if let Some((at, g)) = started.remove(id) {
                    per[g].1.push((r.at - at) as f64);
                    lives.push((r.at - at) as f64);
                }
            }
            _ => {}
        }
    }
    let fleet_hours: f64 = groups.iter().map(|g| g.busy_hours).sum();
    let stray = if fleet_hours > 0.0 { per[groups.len()].0 / fleet_hours } else { 0.0 };
    let all_models: Vec<(String, String)> = per.iter().flat_map(|x| x.2.iter().cloned()).collect();
    for (g, (n, l, m)) in groups.iter_mut().zip(per) {
        g.helper_rate = if g.busy_hours > 0.0 { n / g.busy_hours } else { 0.0 } + stray;
        g.helper_lives = Empirical::new(if l.is_empty() { lives.clone() } else { l });
        g.helper_models = if m.is_empty() { all_models.clone() } else { m };
    }
}

/// Each account's first renewal times (`acct`) and first reading.
pub fn accounts(recs: &[Rec<'_>]) -> Vec<Account> {
    let mut out: Vec<Account> = Vec::new();
    for r in recs {
        let (Some(agent), Some(acct)) = (r.get("agent"), r.get("acct")) else { continue };
        match r.kind {
            "acct" if !out.iter().any(|a| a.acct == acct && a.agent == agent) => out.push(Account {
                agent: agent.into(),
                acct: acct.into(),
                week_renews: r.int("week_renews").unwrap_or(0),
                fable_renews: r.int("fable_renews").unwrap_or(0),
                week: None,
                fable: None,
            }),
            "read" if r.get("src").is_none() => {
                if let Some(a) = out.iter_mut().find(|a| a.acct == acct && a.agent == agent && a.week.is_none()) {
                    a.week = r.num("week");
                    a.fable = r.num("fable");
                }
            }
            _ => {}
        }
    }
    out
}
