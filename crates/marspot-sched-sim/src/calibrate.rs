//! `--beside <events>`: instead, today's rule run beside the record over
//! C2's span and its inputs set against the shell's logged ones.
//!
//! `sched-sim calibrate <trace> [--to <unix>] [--events <alloc_events>]
//! [--log <shell log>]`: C1 and C2 on a collected
//! trace (a file or a directory of day files), printed with every row
//! and difference.  C1 is judged twice: on local use alone, and with
//! each account's use from outside this machine as a load of its own
//! (its estimate is printed on its own line); the exit status is 1
//! unless C1 with it and C2 pass.  The verdict is marked
//! PROVISIONAL until every account has renewed twice inside the data;
//! run it again on a later collection then.

use std::fmt::Write;
use std::path::Path;

use crate::days;

use marspot_agent::sched::external::Rate;
use marspot_agent::sched::sim::calibrate::compare::Row;
use marspot_agent::sched::sim::calibrate::{self, C1, C2, Calibration, RENEWALS};

fn verdict(pass: bool) -> &'static str {
    if pass { "PASS" } else { "FAIL" }
}

fn c1_lines(s: &mut String, name: &str, c: &C1) {
    let n = c.rows.len();
    let ok = |k: usize| c.rows.iter().filter(|r| r.pass[k]).count();
    let mean = |m: Option<f64>| m.map_or("-".to_string(), |m| format!("{:+.1}%", 100.0 * m));
    let _ = writeln!(s, "{name}: account-weeks={n} week_pass={}/{n} fable_pass={}/{n} mean_error week={} fable={} {}", ok(0), ok(1), mean(c.mean[0]), mean(c.mean[1]), verdict(c.pass));
    for r in &c.rows {
        let _ = writeln!(s, "  {}", row(r));
    }
    for (t, id, d) in &c.outs {
        let d = d.map_or("none".to_string(), |d| format!("{d:+}s"));
        let _ = writeln!(s, "  refused at={t} acct=P{id} nearest_run_out={d}");
    }
}

/// An account's use from outside this machine, as estimated: points an
/// hour of Fable and of other models, and the hours of week and window
/// the estimate rests on.
pub fn external(id: u8, r: Option<&Rate>) -> String {
    let r = r.map_or("none".to_string(), |r| format!("fable={:+.3} other={:+.3} pts/h over {:.1}h/{:.1}h", 100.0 * r.per_h[0], 100.0 * r.per_h[1], r.hours[0], r.hours[1]));
    format!("external P{id}: {r}")
}

fn row(r: &Row) -> String {
    let m = |b: bool| if b { "ok" } else { "OFF" };
    format!("P{} {}..{} week rec={:.1} sim={:.1} {} fable rec={:.1} sim={:.1} {}", r.acct, r.from, r.to, r.rec[0], r.sim[0], m(r.pass[0]), r.rec[1], r.sim[1], m(r.pass[1]))
}

/// The report of `c`; `days`: whether the days of its span are whole.
pub fn report(c: &Calibration, days: &str) -> String {
    let mut s = String::new();
    let standing = c.standing();
    let _ = writeln!(s, "span {}..{} ({:.2} days) readings_repeated={}", c.span.0, c.span.1, (c.span.1 - c.span.0) as f64 / 86_400.0, c.dropped);
    let _ = writeln!(s, "{days}");
    let renew: Vec<String> = c.renewals.iter().map(|(id, n)| format!("P{id}:{n}")).collect();
    let _ = writeln!(s, "renewals {} (need {RENEWALS} each) -> {}", renew.join(" "), if standing { "STANDING" } else { "PROVISIONAL" });
    for (t, id, b) in &c.resets {
        let _ = writeln!(s, "reset at={t} acct=P{id} kind={b:?}");
    }
    for (id, r, given) in &c.external {
        let _ = writeln!(s, "{}; given to the run {:.1} pts", external(*id, r.as_ref()), 100.0 * given);
    }
    c1_lines(&mut s, "C1 without external", &c.c1);
    c1_lines(&mut s, "C1 with external", &c.c1_ext);
    if let Some((to, c2)) = &c.c2 {
        let rate = c2.rate.map_or("-".to_string(), |r| format!("{:.0}%", 100.0 * r));
        let hits = c2.matched.iter().filter(|m| m.1.is_some()).count();
        let _ = writeln!(s, "C2 to={to}: matched {hits}/{} ({rate}) {}", c2.matched.len(), verdict(c2.pass));
        for (r, m) in &c2.matched {
            let got = m.map_or("unmatched".to_string(), |m| format!("sim at={} ({:+}s)", m.0, m.0 - r.0));
            let _ = writeln!(s, "  recorded at={} sid={} to=P{} -> {got}", r.0, r.1, r.2);
        }
        for (m, accts) in &c2.inputs {
            let f = |x: &Option<(f64, f64)>| x.map_or("-".to_string(), |(w, f)| format!("{:.0}/{:.0}", 100.0 * w, 100.0 * f));
            let a: Vec<String> = accts.iter().map(|(id, r, s)| format!("P{id} rec={} sim={}", f(r), f(s))).collect();
            let _ = writeln!(s, "  at={} sid={} week/fable used: {}", m.0, m.1, a.join(" "));
        }
        for m in &c2.extra {
            let why = c2.why.iter().find(|w| w.0 == *m).map_or("-", |w| w.1.as_str());
            let _ = writeln!(s, "  sim only at={} sid={} to=P{} why={why}", m.0, m.1, m.2);
        }
        for (m, why) in c2.why.iter().filter(|w| w.1 == "out") {
            let _ = writeln!(s, "  sim refused-pane move at={} sid={} to=P{} why={why}", m.0, m.1, m.2);
        }
        c1_lines(&mut s, "C2 readings (free run)", &c2.readings);
        c2_lines(&mut s, c2);
    }
    let c2 = c.c2.as_ref().is_some_and(|c| c.1.pass);
    let p = if standing { "" } else { " (PROVISIONAL)" };
    let _ = writeln!(s, "verdict without external {}, with external {}{p}", verdict(c.c1.pass && c2), verdict(c.c1_ext.pass && c2));
    s
}

fn pct(a: usize, b: usize) -> String {
    format!("{a}/{b} ({:.1}%)", 100.0 * a as f64 / b.max(1) as f64)
}

/// C2's verdict with each of its numbers.
fn c2_lines(s: &mut String, c2: &C2) {
    use marspot_agent::sched::sim::calibrate::onrecord::{EXEC_ALL, EXEC_KIND, EXEC_S, KIND_N, PER_DAY, SAME};
    let free: Vec<String> = c2.per_day.iter().map(|(k, (r, m, ok))| format!("{k} rec={r:.2} sim={m:.2} {}", if *ok { "ok" } else { "OFF" })).collect();
    let all_ok = c2.per_day.values().all(|d| d.2);
    let _ = writeln!(s, "C2 free run, moves a day per kind (within {:.0}%): {} {}", 100.0 * PER_DAY, free.join("; "), verdict(all_ok));
    let Some(on) = &c2.on else {
        let _ = writeln!(s, "C2 on record: not judged (give --events <alloc_events>) FAIL");
        return;
    };
    let [a, b, c] = on.pass();
    let _ = writeln!(s, "C2 (a) decisions alike at the same second: {} (need {:.0}%) {}", pct(on.beside.same, on.beside.looked), 100.0 * SAME, verdict(a));
    let mut causes: std::collections::BTreeMap<&str, usize> = Default::default();
    on.beside.otherwise.iter().for_each(|o| *causes.entry(o.by.first().copied().filter(|_| o.by.len() == 1).unwrap_or("several")).or_default() += 1);
    let causes: Vec<String> = causes.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let _ = writeln!(s, "  decided otherwise, by the input that alone turns it: {}", causes.join(" "));
    let (n, hit) = on.matched();
    let kinds: Vec<String> = on.kinds.iter().map(|(k, (n, h))| format!("{k} {}", pct(*h, *n))).collect();
    let _ = writeln!(s, "C2 (b) moves carried out within {EXEC_S}s of the record's: {} (need {:.0}%; each kind with {KIND_N}+ moves {:.0}%): {} {}", pct(hit, n), 100.0 * EXEC_ALL, 100.0 * EXEC_KIND, kinds.join("; "), verdict(b));
    for m in &on.unmatched {
        let _ = writeln!(s, "  recorded, not carried out: at={} sid={} to=P{} why={}", m.0, m.1, m.2, m.3);
    }
    for m in &on.sim_only {
        let _ = writeln!(s, "  carried out, not recorded: at={} sid={} to=P{} why={}", m.0, m.1, m.2, m.3);
    }
    let explained = on.held.iter().filter(|h| h.cause.is_some()).count();
    let _ = writeln!(s, "C2 (c) decided alike, not carried out by the shell within {EXEC_S}s: {} explained {}", pct(explained, on.held.len()), verdict(c));
    for h in &on.held {
        let (t, sid, to, why) = &h.carry;
        let _ = writeln!(s, "  at={t} sid={sid} to=P{to} why={why}: {}", h.cause.as_deref().unwrap_or("UNEXPLAINED"));
        for e in h.evidence.iter().take(3) {
            let _ = writeln!(s, "    {e}");
        }
    }
    let _ = writeln!(s, "C2 {}", verdict(c2.pass));
}

/// `calibrate <trace> [--to <unix>]`: true when C1 and C2 pass.
pub fn cmd(args: &[String]) -> Result<(bool, String), String> {
    let path = args.first().ok_or("usage: sched-sim calibrate <trace> [--to <unix>]")?;
    let to = match args.iter().position(|a| a == "--to") {
        Some(i) => Some(args.get(i + 1).and_then(|v| v.parse().ok()).ok_or("--to needs a unix second")?),
        None => None,
    };
    let text = crate::genload::read_trace(Path::new(path)).map_err(|e| format!("{path}: {e}"))?;
    if let Some(i) = args.iter().position(|a| a == "--beside") {
        let ev = args.get(i + 1).ok_or("--beside needs the shell's event log")?;
        let events = crate::genload::read_trace(Path::new(ev)).map_err(|e| format!("{ev}: {e}"))?;
        let all = marspot_agent::sched::sim::trace::rows(&text);
        let t1 = to.or_else(|| calibrate::executor_from(&all)).ok_or("no span: give --to")?;
        let b = calibrate::beside::beside(&text, &events, t1)?;
        let days = days::line(&[Path::new(ev)], &events, days::Form::Events, Some("claude"), b.span);
        return Ok((true, format!("{days}\n{}", calibrate::beside::report_of(&b, args.iter().any(|a| a == "--lines")))));
    }
    let read = |k: &str| -> Result<Option<String>, String> {
        match args.iter().position(|a| a == k) {
            Some(i) => {
                let p = args.get(i + 1).ok_or(format!("{k} needs a path"))?;
                crate::genload::read_trace(Path::new(p)).map(Some).map_err(|e| format!("{p}: {e}"))
            }
            None => Ok(None),
        }
    };
    let (events, log) = (read("--events")?, read("--log")?);
    let src = calibrate::Sources { events: events.as_deref(), log: log.as_deref() };
    let c = calibrate::calibrate_with(&text, to, src)?;
    let pass = c.c1_ext.pass && c.c2.as_ref().is_some_and(|x| x.1.pass);
    let days = days::line(&[Path::new(path)], &text, days::Form::Trace, None, c.span);
    Ok((pass, report(&c, &days)))
}
