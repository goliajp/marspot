//! C2's differences taken apart: today's rule run beside the record
//! (`sim::shadow`) over C2's span, its inputs set against the ones the
//! shell logged with each decision, field by field, and the moves the
//! main thread would carry out against the record's.

use std::collections::BTreeMap;
use std::fmt::Write;

use super::cut;
use crate::sched::drive::clock::counts_today;
use crate::sched::sim::shadow::{self, Shadow};
use crate::sched::sim::trace::get;
use crate::sched::sim::{Config, Kind};

/// The shell's logged decisions of the windowed agent (`would_move`; a
/// `moved` line comes after the move took effect): when, pane, the
/// account it named, why, the line after the fixed columns.
fn logged<'a>(events: &'a str, agent: &str, (t0, t1): (i64, i64)) -> Vec<(i64, u64, u8, &'a str, &'a str)> {
    events
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.splitn(7, '\t').collect();
            let t: i64 = f.first()?.parse().ok()?;
            if f.len() != 7 || f[1] != agent || f[3] != "would_move" || t < t0 || t > t1 {
                return None;
            }
            let why = get(f[6], "why")?;
            let to = get(f[6], "to")?.strip_prefix('P')?.parse().ok()?;
            (why != "leave_early").then_some((t, f[2].parse().ok()?, to, why, f[6]))
        })
        .collect()
}

/// What the record's moves of today's rule give the shadow run.
fn counts(all: &[(i64, &str, &str)], agent: &str, origin: i64) -> (Vec<i64>, Vec<i64>, Vec<(i64, u64)>) {
    let (mut day, mut band, mut resting) = (Vec::new(), Vec::new(), Vec::new());
    for r in all.iter().filter(|r| r.1 == "move" && get(r.2, "agent") == Some(agent) && get(r.2, "by") == Some("rule")) {
        let (Some(why), Some(sid)) = (get(r.2, "why"), get(r.2, "sid").and_then(|x| x.parse::<u64>().ok())) else { continue };
        let t = r.0 - origin;
        if counts_today(why) {
            day.push(t);
        }
        if matches!(why, "plan" | "rescue" | "u_out" | "waste") {
            band.push(t);
        }
        if why != "out" {
            resting.push((t, sid));
        }
    }
    resting.sort_unstable();
    (day, band, resting)
}

/// The report of the shadow run over `text` cut to [first reading, `t1`].
pub fn report(text: &str, events: &str, t1: i64) -> Result<String, String> {
    let all = crate::sched::sim::trace::rows(text);
    let c = cut::cut(text, None, Some(t1))?;
    let logs = logged(events, &c.agent, (c.from, c.to));
    let (day, band, resting) = counts(&all, &c.agent, c.origin);
    let mut looks: Vec<(i64, u64)> = logs.iter().map(|l| (l.0 - c.origin, l.1)).collect();
    looks.sort_unstable();
    looks.dedup();
    let readings = c.readings.iter().map(|r| ((r.row - c.origin).max(0), r.acct, r.week, r.fable, r.renews - c.origin)).collect();
    let sh = Shadow { looks, day, band, resting, readings };
    let mut cfg = Config::new(&c.script, Kind::Today, "calibrate", 0);
    cfg.warmup = 0;
    cfg.probes = &c.probes;
    cfg.feeds = &c.feeds;
    cfg.rebinds = &c.rebinds;
    cfg.sets = &c.sets;
    cfg.before = Some(&c.before);
    cfg.moves = &c.moves;
    cfg.shadow = Some(&sh);
    let o = crate::sched::sim::run(&cfg);
    let sim: BTreeMap<(i64, u64), &str> = o.log.iter().filter(|l| l.1 == "sim.look").filter_map(|l| Some(((l.0 + c.origin, get(&l.2, "sid")?.parse().ok()?), l.2.as_str()))).collect();
    let mut s = String::new();
    let mut fields: BTreeMap<String, (usize, i64, u64)> = BTreeMap::new();
    let (mut same, mut n) = (0, 0);
    let mut causes: BTreeMap<&str, usize> = BTreeMap::new();
    for (t, sid, to, why, line) in &logs {
        let Some(got) = sim.get(&(*t, *sid)) else {
            let _ = writeln!(s, "  not looked at={t} sid={sid}");
            continue;
        };
        n += 1;
        let want = format!("to=P{to}({why})");
        let agree = got.contains(&format!(" {want} "));
        same += usize::from(agree);
        let diff = shadow::differ(line, got);
        for d in &diff {
            fields.entry(d.clone()).or_insert((0, *t, *sid)).0 += 1;
        }
        if !agree {
            let to_sim = get(got, "to").unwrap_or("-");
            let by = shadow::attribute(line, got);
            for g in &by {
                *causes.entry(*g).or_default() += 1;
            }
            let by = if by.is_empty() { "several together".to_string() } else { by.join(",") };
            let _ = writeln!(s, "  decides otherwise at={t} sid={sid} shell={want} sim={to_sim} turned by: {by}; inputs differ in: {}", diff.join(","));
        }
    }
    let mut head = format!("beside the record {}..{}: {n} logged decisions looked at, {same} decided alike\n", c.from, c.to);
    for (k, (count, t, sid)) in &fields {
        let _ = writeln!(head, "  input {k}: differs at {count} of {n} (first at={t} sid={sid})");
    }
    let causes: Vec<String> = causes.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let _ = writeln!(head, "  decided otherwise: {}, turned alone by: {}", n - same, causes.join(" "));
    let carries: Vec<String> = o.log.iter().filter(|l| l.1 == "sim.carry").map(|l| format!("  carried at={} {}", l.0 + c.origin, l.2)).collect();
    let _ = writeln!(head, "the main thread beside the record would carry out {} moves", carries.len());
    Ok(head + &s + &carries.join("\n") + "\n")
}
