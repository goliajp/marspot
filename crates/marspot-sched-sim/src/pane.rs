//! `sched-sim pane <trace> --sid N --from <unix> --to <unix> [--fit <trace>]`:
//! one pane of a record, from the accounts and panes as the record has
//! them at `--from`.
//!
//! First beside the record's own moves: at each reading, v5's best move
//! for the pane, whether or not it was free to be moved (`asked`).
//! Then today's rule and v5 each playing the span from that start: the
//! pane's moves and refusals under each.  Seconds are from `--from`.  A
//! pane's day mean is built from the span alone: start a day before the
//! hours asked about.

use std::path::Path;

use marspot_agent::sched::level2::objective::Params;
use marspot_agent::sched::level2::{Limits, Profile};
use marspot_agent::sched::sim::calibrate::cut::{self, Cut};
use marspot_agent::sched::sim::{self, Config, Kind, Outcome};

use crate::genload::read_trace;

fn play(c: &Cut, policy: Kind, sid: u64) -> Outcome {
    let mut cfg = Config::new(&c.script, policy, "pane", 0);
    cfg.warmup = 0;
    cfg.limits = Limits::of(Profile::Balanced);
    cfg.params = Params::of(Profile::Balanced);
    cfg.feeds = &c.feeds;
    cfg.rebinds = &c.rebinds;
    cfg.sets = &c.sets;
    cfg.before = Some(&c.before);
    cfg.moves = if policy == Kind::Actual { &c.moves } else { &c.external };
    cfg.ask = Some(sid);
    sim::run(&cfg)
}

pub fn cmd(args: &[String]) -> Result<String, String> {
    let flag = |n: &str| args.iter().position(|a| a == n).and_then(|i| args.get(i + 1));
    let num = |n: &str| flag(n).map(|v| v.parse::<i64>().map_err(|_| format!("{n} {v}: not a number"))).transpose();
    let read = |p: &str| read_trace(Path::new(p)).map_err(|e| format!("{p}: {e}"));
    let text = read(args.first().ok_or("a trace is needed")?)?;
    let sid = num("--sid")?.ok_or("--sid is needed")? as u64;
    let mut c = cut::cut(&text, num("--from")?, num("--to")?)?;
    if let Some(p) = flag("--fit") {
        c.script.resets_per_day = sim::r#gen::fit(&read(p)?).ok_or("--fit: no pane lines")?.resets;
    }
    if !c.script.panes.iter().any(|p| p.sid == sid) {
        return Err(format!("pane {sid} is not in the span"));
    }
    let mine = format!("sid={sid} ");
    let path = Path::new(&args[0]);
    let days = crate::days::line(&[path], &text, crate::days::Form::Trace, Some(&c.agent), (c.from, c.to));
    let mut out = format!("from={} span_h={:.2}\n{days}\n", c.from, (c.to - c.from) as f64 / 3600.0);
    for (t, _, l) in play(&c, Kind::Actual, sid).log.iter().filter(|l| l.1 == "sim.v5.pane") {
        out.push_str(&format!("asked t={t} {l}\n"));
    }
    for p in [Kind::Today, Kind::V5] {
        let o = play(&c, p, sid);
        out.push_str(&format!("played {} switches={} refusals={} unmet={:.5}\n", p.name(), o.sum.switches, o.sum.refusals, o.sum.unmet));
        let of_pane = |l: &&(i64, &'static str, String)| matches!(l.1, "sim.switch" | "sim.refused" | "sim.value" | "sim.v5.target") && format!("{} ", l.2).starts_with(&mine);
        for (t, tag, l) in o.log.iter().filter(of_pane) {
            out.push_str(&format!("  {} t={t} {tag} {l}\n", p.name()));
        }
    }
    Ok(out)
}
