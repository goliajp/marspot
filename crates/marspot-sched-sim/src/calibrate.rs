//! `sched-sim calibrate <trace> [--to <unix>]`: C1 and C2 on a collected
//! trace (a file or a directory of day files), printed with every row
//! and difference; exits 1 unless both pass.  The verdict is marked
//! PROVISIONAL until every account has renewed twice inside the data;
//! run it again on a later collection then.

use std::fmt::Write;
use std::path::Path;

use marspot_agent::sched::sim::calibrate::compare::Row;
use marspot_agent::sched::sim::calibrate::{self, C1, Calibration, RENEWALS};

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

fn row(r: &Row) -> String {
    let m = |b: bool| if b { "ok" } else { "OFF" };
    format!("P{} {}..{} week rec={:.1} sim={:.1} {} fable rec={:.1} sim={:.1} {}", r.acct, r.from, r.to, r.rec[0], r.sim[0], m(r.pass[0]), r.rec[1], r.sim[1], m(r.pass[1]))
}

pub fn report(c: &Calibration) -> String {
    let mut s = String::new();
    let standing = c.standing();
    let _ = writeln!(s, "span {}..{} ({:.2} days) readings_repeated={}", c.span.0, c.span.1, (c.span.1 - c.span.0) as f64 / 86_400.0, c.dropped);
    let renew: Vec<String> = c.renewals.iter().map(|(id, n)| format!("P{id}:{n}")).collect();
    let _ = writeln!(s, "renewals {} (need {RENEWALS} each) -> {}", renew.join(" "), if standing { "STANDING" } else { "PROVISIONAL" });
    for (t, id, b) in &c.resets {
        let _ = writeln!(s, "reset at={t} acct=P{id} kind={b:?}");
    }
    c1_lines(&mut s, "C1", &c.c1);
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
        c1_lines(&mut s, "C2 readings", &c2.readings);
    }
    let all = c.c1.pass && c.c2.as_ref().is_some_and(|c| c.1.pass);
    let _ = writeln!(s, "verdict {}{}", verdict(all), if standing { "" } else { " (PROVISIONAL)" });
    s
}

/// `calibrate <trace> [--to <unix>]`: true when C1 and C2 pass.
pub fn cmd(args: &[String]) -> Result<(bool, String), String> {
    let path = args.first().ok_or("usage: sched-sim calibrate <trace> [--to <unix>]")?;
    let to = match args.iter().position(|a| a == "--to") {
        Some(i) => Some(args.get(i + 1).and_then(|v| v.parse().ok()).ok_or("--to needs a unix second")?),
        None => None,
    };
    let text = crate::genload::read_trace(Path::new(path)).map_err(|e| format!("{path}: {e}"))?;
    let c = calibrate::calibrate(&text, to)?;
    let pass = c.c1.pass && c.c2.as_ref().is_some_and(|x| x.1.pass);
    Ok((pass, report(&c)))
}
