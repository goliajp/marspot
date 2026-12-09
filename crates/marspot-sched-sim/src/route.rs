//! `sched-sim route <alloc_events> --log <shell log>... [--from <unix>]
//! [--to <unix>]`: the routing table's live placements, each set against
//! the `sched.route.shadow` line the shell logged for it.
//!
//! A live placement is a `routed` fact of the event log: a helper, a
//! refused pane or a badge click the caller placed where the table said.
//! Its shadow line is the one of the same kind (and, for a pane, the same
//! sid) nearest its time, at most `WINDOW_MS` either side, each line
//! paired once, placements taken oldest first.  The fact's time is whole
//! seconds and taken on either side of the line: a pane's after the line
//! in the same call, a helper's at the start of its pick, before the
//! feeds are read and the accounts' pick lock is waited on, so its line
//! can be seconds later.  Helper lines carry no sid, so two helpers
//! started close together are told apart by time alone.
//!
//! The table's pick and its line's `table=` are the same account, so a
//! `mismatched` pair means the line paired is not the placement's own:
//! its own is missing from the logs given and another of the same kind
//! was near.  Only the shell picks helpers and logs these lines (the
//! accounts' pick lock is also taken by embedding processes, which
//! write neither), so its log is the one to pass.
//!
//! The ladder's steps logged in range (`sched.gate*`,
//! `sched.exec.rollback`) say whether the table was live at all.
//! Rotated logs are read when given unpacked: a `.gz` is refused, pass
//! `<(gunzip -c <file>)` for it.

use std::fmt::Write;
use std::path::Path;

use crate::words::get;

/// How far a shadow line may be from its placement's time, either side,
/// ms.  A pane's line is under a second off; a helper's waits, after its
/// time is taken, on reading the feeds from disk and on the pick lock
/// while another process's pick holds it, seconds at worst.  Ten keeps
/// that slack while the old 60 s reach paired other helpers' lines.
pub const WINDOW_MS: i64 = 10_000;

/// Log tags whose message carries the ladder's `step=`.
const LADDER_TAGS: [&str; 5] = ["sched.gate", "sched.gate.capped", "sched.gate.advance", "sched.exec.rollback", "sched.gate.reset"];

/// One `routed` fact.
#[derive(Debug, PartialEq)]
pub struct Placed<'a> {
    pub at: i64,
    pub sid: &'a str,
    pub to: &'a str,
    pub kind: &'a str,
    pub detail: &'a str,
}

/// One shell log line: its time in ms, tag, message.
struct LogLine<'a> {
    ms: i64,
    stamp: &'a str,
    tag: &'a str,
    msg: &'a str,
}

fn log_line(l: &str) -> Option<LogLine<'_>> {
    let f: Vec<&str> = l.splitn(8, '\t').collect();
    if f.len() != 8 {
        return None;
    }
    Some(LogLine { ms: f[1].parse().ok()?, stamp: f[0], tag: f[6], msg: f[7] })
}

/// The `routed` facts in `span`, oldest first.
pub fn placements(events: &str, (from, to): (i64, i64)) -> Vec<Placed<'_>> {
    let mut out: Vec<Placed> = events
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.splitn(7, '\t').collect();
            let at: i64 = f.first()?.parse().ok()?;
            (f.len() == 7 && f[1] == "claude" && f[3] == "routed" && (from..=to).contains(&at)).then(|| Placed { at, sid: f[2], to: f[4], kind: get(f[6], "for").unwrap_or("-"), detail: f[6] })
        })
        .collect();
    out.sort_by_key(|p| p.at);
    out
}

/// Each placement's shadow line, `placed` oldest first: of the lines
/// not yet paired, the one of the same kind (same sid for a pane)
/// nearest the middle of the placement's second, within the window.
fn shadows<'a>(placed: &[Placed], logs: &[LogLine<'a>]) -> Vec<Option<(&'a str, &'a str)>> {
    let shadow: Vec<&LogLine> = logs.iter().filter(|l| l.tag == "sched.route.shadow").collect();
    let mut taken = vec![false; shadow.len()];
    placed
        .iter()
        .map(|p| {
            let mid = p.at * 1000 + 500;
            let i = (0..shadow.len())
                .filter(|&i| !taken[i] && (shadow[i].ms - mid).abs() <= WINDOW_MS)
                .filter(|&i| get(shadow[i].msg, "kind") == Some(p.kind) && (p.kind == "helper" || get(shadow[i].msg, "sid") == Some(p.sid)))
                .min_by_key(|&i| (shadow[i].ms - mid).abs())?;
            taken[i] = true;
            Some((shadow[i].stamp, shadow[i].msg))
        })
        .collect()
}

/// The ladder's lines in `span`: the step of the last one before it,
/// and each change of step within it with its tag.
fn ladder(logs: &[LogLine], (from, to): (i64, i64)) -> String {
    let steps: Vec<(&LogLine, &str)> = logs.iter().filter(|l| LADDER_TAGS.contains(&l.tag)).filter_map(|l| Some((l, get(l.msg, "step")?))).collect();
    let before = steps.iter().rev().find(|(l, _)| l.ms / 1000 < from).map(|(_, s)| *s);
    let within: Vec<&(&LogLine, &str)> = steps.iter().filter(|(l, _)| (from..=to).contains(&(l.ms / 1000))).collect();
    let mut s = String::new();
    let _ = writeln!(s, "ladder before range: {}", before.map_or("no line".to_string(), |b| format!("step={b}")));
    let _ = writeln!(s, "ladder lines in range: {}", within.len());
    let mut was = before;
    for (l, step) in &within {
        if Some(*step) != was || l.tag != "sched.gate" && l.tag != "sched.gate.capped" {
            let _ = writeln!(s, "  {} {} step={step}", l.stamp, l.tag);
        }
        was = Some(*step);
    }
    let mut seen: Vec<&str> = within.iter().map(|(_, s)| *s).collect();
    seen.sort_unstable();
    seen.dedup();
    let _ = writeln!(s, "ladder steps seen in range: {}", if seen.is_empty() { "-".to_string() } else { seen.join(",") });
    s
}

/// The report over the event log's text and the shell logs' text.
pub fn report(events: &str, logs: &[String], span: (i64, i64)) -> String {
    // logs may be given in any order, a rotated one after the current one
    let mut lines: Vec<LogLine> = logs.iter().flat_map(|t| t.lines().filter_map(log_line)).collect();
    lines.sort_by_key(|l| l.ms);
    let word = |v: i64, edge: i64| if v == edge { "-".to_string() } else { v.to_string() };
    let mut s = format!("range: from={} to={}\n", word(span.0, i64::MIN), word(span.1, i64::MAX));
    s += &ladder(&lines, span);
    let placed = placements(events, span);
    if placed.is_empty() {
        s += "no live placement (routed fact) in range: the table placed nothing live\n";
        s += "placements=0 agree=0 mismatched=0 no_shadow=0\n";
        return s;
    }
    let (mut agree, mut mismatched, mut none) = (0, 0, 0);
    for (p, shadow) in placed.iter().zip(shadows(&placed, &lines)) {
        let what = if p.kind == "helper" { "helper".to_string() } else { format!("{} sid={}", p.kind, p.sid) };
        let _ = write!(s, "at={} {what} to=P{} {}", p.at, p.to, p.detail.split(' ').filter(|w| !w.starts_with("for=")).collect::<Vec<_>>().join(" "));
        match shadow {
            Some((stamp, msg)) => {
                let table = get(msg, "table").unwrap_or("-");
                let same = table.strip_prefix('P') == Some(p.to);
                if same { agree += 1 } else { mismatched += 1 }
                let _ = writeln!(s, " shadow={stamp} table={table} {}", if same { "agree" } else { "mismatched" });
            }
            None => {
                none += 1;
                let _ = writeln!(s, " shadow=none");
            }
        }
    }
    let _ = writeln!(s, "placements={} agree={agree} mismatched={mismatched} no_shadow={none}", placed.len());
    s
}

pub fn cmd(args: &[String]) -> Result<String, String> {
    const USAGE: &str = "usage: sched-sim route <alloc_events> --log <shell log>... [--from <unix>] [--to <unix>]";
    let dir = args.first().filter(|a| !a.starts_with("--")).ok_or(USAGE)?;
    let (mut logs, mut from, mut to) = (Vec::new(), i64::MIN, i64::MAX);
    let mut it = args[1..].iter();
    while let Some(flag) = it.next() {
        let v = it.next().ok_or(USAGE)?;
        let unix = || v.parse::<i64>().map_err(|_| format!("{flag} needs a unix second"));
        match flag.as_str() {
            "--log" if v.ends_with(".gz") => return Err(format!("{v}: a .gz log is not read; pass <(gunzip -c {v})")),
            "--log" => logs.push(std::fs::read_to_string(v).map_err(|e| format!("{v}: {e}"))?),
            "--from" => from = unix()?,
            "--to" => to = unix()?,
            _ => return Err(USAGE.into()),
        }
    }
    if logs.is_empty() {
        return Err(USAGE.into());
    }
    let events = crate::genload::read_trace(Path::new(dir)).map_err(|e| format!("{dir}: {e}"))?;
    Ok(report(&events, &logs, (from, to)))
}

#[cfg(test)]
#[path = "route_tests.rs"]
mod tests;
