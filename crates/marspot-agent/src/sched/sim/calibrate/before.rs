//! What the record says came before a cut: for each pane open at its
//! start, what the shell had kept of it then (its use over the window
//! speeds are measured on, its last binding and the account it left,
//! its resting moves of the week), and the moves of the day
//! and the hour, which its limits count.  A run that starts without
//! them reads every pane as new and unmeasured.

use std::collections::BTreeMap;

use crate::quota::speed::WINDOW_S;
use crate::sched::drive::clock::{DAY_S, WEEK_S, counts_today};
use crate::sched::sim::engine::{Before, History};
use crate::sched::sim::trace::get;

const HOUR_S: i64 = 3600;

/// Today's rule's moves before `t0`: when, pane, why.
fn rule_moves<'a>(all: &[(i64, &str, &'a str)], agent: &str, t0: i64) -> Vec<(i64, u64, &'a str)> {
    all.iter()
        .filter(|r| r.1 == "move" && r.0 < t0 && get(r.2, "agent") == Some(agent) && get(r.2, "by") == Some("rule"))
        .filter_map(|r| Some((r.0, get(r.2, "sid")?.parse().ok()?, get(r.2, "why")?)))
        .collect()
}

/// `open`: the panes open at `t0`; `lines`: each pane's accounts over time.
pub fn before(all: &[(i64, &str, &str)], agent: &str, open: &[u64], lines: &BTreeMap<u64, Vec<(i64, u8)>>, t0: i64, origin: i64) -> Before {
    let moves = rule_moves(all, agent, t0);
    let since = |span: i64| move |m: &&(i64, u64, &str)| t0 - m.0 <= span;
    let mut panes = Vec::new();
    for &sid in open {
        let mine = |r: &&(i64, &str, &str)| get(r.2, "agent") == Some(agent) && get(r.2, "sid").and_then(|x| x.parse::<u64>().ok()) == Some(sid);
        let Some(first) = all.iter().filter(mine).map(|r| r.0).min() else { continue };
        let mut uses: BTreeMap<i64, [f64; 2]> = BTreeMap::new();
        for r in all.iter().filter(|r| r.1 == "use" && r.0 < t0 && t0 - r.0 < WINDOW_S).filter(mine) {
            let pts = get(r.2, "pts").and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0);
            uses.entry(r.0 - origin).or_default()[usize::from(get(r.2, "class") != Some("fable"))] += pts / 100.0;
        }
        let v: Vec<&(i64, u8)> = lines.get(&sid).map(|v| v.iter().take_while(|x| x.0 < t0).collect()).unwrap_or_default();
        let change = v.windows(2).rfind(|w| w[0].1 != w[1].1);
        let bound_at = change.map(|w| w[1].0).or(v.first().map(|x| x.0)).map(|t| t - origin);
        let left = change.map(|w| (w[0].1, w[1].0 - origin));
        let rest_moves = moves.iter().filter(since(WEEK_S)).filter(|m| m.1 == sid && m.2 != "out").map(|m| m.0 - origin).collect();
        panes.push(History { sid, watched: first - origin, uses: uses.into_iter().collect(), bound_at, left, rest_moves });
    }
    let day = moves.iter().filter(since(DAY_S)).filter(|m| counts_today(m.2)).map(|m| m.0 - origin).collect();
    let band = moves.iter().filter(since(HOUR_S)).filter(|m| matches!(m.2, "plan" | "rescue" | "u_out" | "waste" | "lapse") || m.2.starts_with("lapse-")).map(|m| m.0 - origin).collect();
    Before { panes, day, band }
}
