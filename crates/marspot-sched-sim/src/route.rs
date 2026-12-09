//! `sched-sim route <alloc_events> --log <shell log>... [--from <unix>]
//! [--to <unix>]`: the routing table's live placements, each set against
//! the `sched.route.shadow` line the shell logged for it.
//!
//! A live placement is a `routed` fact of the event log: a helper, a
//! refused pane or a badge click the caller placed where the table said.
//! Placements are taken oldest first and each line is paired once.  The
//! shell writes the fact's time on its line as `at=` and numbers each
//! line that can become a fact, `seq=`, which the fact repeats: its
//! shadow line is the one of the same kind, `at=` and `seq=` and, for a
//! pane, sid.  `at=` alone is whole seconds and a helper's line has no
//! sid, while every Claude helper pick logs a line and only the picks
//! the caller acted on leave a fact, so without `seq=` a pick declined
//! in the same second could take an accepted helper's line.  `seq=`
//! counts from 1 again when the shell restarts: a fact pairs with a line
//! of another shell process only if that process logged the same kind,
//! second and number, which takes a restart within the second.  A fact
//! whose line is in none of the logs given shows `no_shadow`.
//!
//! Facts and lines from shells before `seq=` was logged pair by kind,
//! `at=` and sid alone.  Lines without `at=`, from shells before it was
//! logged, are paired by time.  The fact's time is whole seconds, taken
//! at the start of a helper's pick, which then reads the feeds and
//! waits on the accounts' pick lock before it logs: the helper takes the
//! earliest unpaired helper line in `[at, at + HELPER_REACH_MS]` ms.  A
//! pane's line is logged in the second of its fact: it takes the line
//! with its sid nearest that second within a second either side.  By
//! time, two helpers whose feed reads let the later one take the lock
//! first get each other's lines, and a helper whose own line is past
//! the reach gets another's, which can take the next helper's line in
//! turn.
//!
//! The table's pick and its line's `table=` are the same account, so a
//! `mismatched` pair means the line paired is not the placement's own,
//! which only pairing by time can do: its own is missing from the logs
//! given and another of the same kind was near.  The reverse does not
//! hold: a wrong line that names the same account shows `agree`, so by
//! time `agree` does not prove the pairing.  Only the shell picks
//! helpers, logs these lines and writes these facts (the accounts' pick
//! lock is also taken by embedding processes, which write neither), so
//! its log is the one to pass.
//!
//! The ladder's steps logged in range (`sched.gate*`,
//! `sched.exec.rollback`) say whether the table was live at all.
//! Rotated logs are read when given unpacked: a `.gz` is refused, pass
//! `<(gunzip -c <file>)` for it.

use std::fmt::Write;
use std::path::Path;

use crate::words::get;

/// How long after its fact's whole second a helper's line without `at=`
/// may be logged, ms: 1 s for the second's rounding, 5 s for the pick
/// lock (a pick gives up after `PICK_WAIT` in marspot-accounts' lock.rs
/// and logs nothing), and 2 s for reading the feeds.
pub const HELPER_REACH_MS: i64 = 1_000 + 5_000 + 2_000;

/// How far a pane's line without `at=` may be from its fact's whole
/// second, either side, ms.
pub const PANE_REACH_MS: i64 = 1_000;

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

/// Each placement's shadow line, `placed` oldest first, `logs` in time
/// order: of the lines not yet paired, the one of the same kind (same
/// sid for a pane), the same `at=` and the same `seq=` or none on both;
/// failing that, for a fact without `seq=`, of the lines with no `at=`,
/// the one the module doc says by time.
fn shadows<'a>(placed: &[Placed], logs: &[LogLine<'a>]) -> Vec<Option<(&'a str, &'a str)>> {
    let shadow: Vec<&LogLine> = logs.iter().filter(|l| l.tag == "sched.route.shadow").collect();
    let mut taken = vec![false; shadow.len()];
    placed
        .iter()
        .map(|p| {
            let (at, seq) = (p.at.to_string(), get(p.detail, "seq"));
            let open = |i: &usize| !taken[*i] && get(shadow[*i].msg, "kind") == Some(p.kind) && (p.kind == "helper" || get(shadow[*i].msg, "sid") == Some(p.sid));
            let exact = (0..shadow.len()).filter(open).find(|&i| get(shadow[i].msg, "at") == Some(at.as_str()) && get(shadow[i].msg, "seq") == seq);
            let by_time = || {
                let mut untimed = (0..shadow.len()).filter(open).filter(|&i| get(shadow[i].msg, "at").is_none());
                let (start, mid) = (p.at * 1000, p.at * 1000 + 500);
                match p.kind {
                    "helper" => untimed.find(|&i| (start..=start + HELPER_REACH_MS).contains(&shadow[i].ms)),
                    _ => untimed.filter(|&i| (start - PANE_REACH_MS..=start + PANE_REACH_MS).contains(&shadow[i].ms)).min_by_key(|&i| (shadow[i].ms - mid).abs()),
                }
            };
            let i = exact.or_else(|| seq.is_none().then(by_time).flatten())?;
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
    let days = crate::days::line(&[Path::new(dir)], &events, crate::days::Form::Events, Some("claude"), (from, to));
    Ok(format!("{days}\n{}", report(&events, &logs, (from, to))))
}

#[cfg(test)]
#[path = "route_tests.rs"]
mod tests;
