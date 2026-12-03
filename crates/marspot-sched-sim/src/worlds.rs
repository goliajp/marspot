//! `sched-sim worlds --fit <trace> [--worlds base,pure,twins,slack]
//! [--seeds N] [--weeks N] [--warmup N] [--policies today,value,v5]
//! [--profile steady|balanced|full] [--threads N]`: the
//! world check (`sim::gauge`, `sim::verdict`).
//!
//! Prints each run, each world's mean per policy with J's parts, and for every policy
//! but today's rule each world's difference from it with its 95%
//! interval and the verdict.  Exits 0 when every world passes for every
//! policy judged, 1 otherwise.

use std::path::PathBuf;
use std::time::Instant;

use marspot_agent::sched::level2::objective::Params;
use marspot_agent::sched::level2::{Limits, Profile};
use marspot_agent::sched::sim::gauge::{self, Cell, Spec};
use marspot_agent::sched::sim::verdict::{self, METRICS};
use marspot_agent::sched::sim::{self, Kind, world};

pub struct Args {
    fit: PathBuf,
    worlds: Vec<&'static world::World>,
    seeds: u64,
    weeks: u32,
    warmup: usize,
    policies: Vec<Kind>,
    profile: Profile,
    threads: usize,
}

pub fn parse(args: &[String]) -> Result<Args, String> {
    let names = |v: &str| v.split(',').map(|w| world::world(w).ok_or_else(|| format!("no world {w}"))).collect::<Result<Vec<_>, _>>();
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get().saturating_sub(2).max(1));
    let mut a = Args { fit: PathBuf::new(), worlds: names("base,pure,twins,slack")?, seeds: 20, weeks: 4, warmup: 1, policies: vec![Kind::Today, Kind::Value, Kind::V5], profile: Profile::Balanced, threads };
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let v = it.next().ok_or_else(|| format!("{flag} needs a value"))?;
        let n = || v.parse::<u64>().map_err(|_| format!("{flag}: not a number: {v}"));
        match flag.as_str() {
            "--fit" => a.fit = PathBuf::from(v),
            "--worlds" => a.worlds = names(v)?,
            "--seeds" => a.seeds = n()?,
            "--weeks" => a.weeks = n()? as u32,
            "--warmup" => a.warmup = n()? as usize,
            "--threads" => a.threads = n()?.max(1) as usize,
            "--policies" => a.policies = v.split(',').map(|p| Kind::parse(p).ok_or_else(|| format!("no policy {p}"))).collect::<Result<_, _>>()?,
            "--profile" => a.profile = [Profile::Steady, Profile::Balanced, Profile::Full].into_iter().find(|p| p.word() == v).ok_or_else(|| format!("no profile {v}"))?,
            _ => return Err(format!("unknown flag {flag}")),
        }
    }
    if a.fit.as_os_str().is_empty() {
        return Err("--fit is needed: the worlds are generated from it".into());
    }
    if a.warmup >= a.weeks as usize {
        return Err(format!("--warmup {} of --weeks {}: no week is counted", a.warmup, a.weeks));
    }
    if a.seeds < verdict::MIN_SEEDS as u64 {
        return Err(format!("--seeds {}: an interval needs {}", a.seeds, verdict::MIN_SEEDS));
    }
    if a.policies.iter().all(|p| *p == Kind::Today) {
        return Err("--policies: nothing to judge against today's rule".into());
    }
    if !a.policies.contains(&Kind::Today) {
        a.policies.insert(0, Kind::Today);
    }
    Ok(a)
}

pub fn run(a: &Args) -> Result<(bool, String), String> {
    let text = crate::genload::read_trace(&a.fit).map_err(|e| format!("{}: {e}", a.fit.display()))?;
    let fit = sim::r#gen::fit(&text).ok_or_else(|| format!("{}: no pane lines", a.fit.display()))?;
    let spec = Spec { fit: &fit, worlds: a.worlds.clone(), seeds: (1..=a.seeds).collect(), weeks: a.weeks, warmup: a.warmup, policies: a.policies.clone(), params: Params::of(a.profile), limits: Limits::of(a.profile), threads: a.threads };
    let t0 = Instant::now();
    let cells = gauge::run(&spec)?;
    let mut s = format!("worlds seeds={} weeks={} warmup={} profile={} threads={} wall_s={:.1}\n", a.seeds, a.weeks, a.warmup, a.profile.word(), a.threads, t0.elapsed().as_secs_f64());
    s.push_str("run\tworld\tseed\tpolicy\tj\tj_measured\tlapse_f\tswitches_day\tdigest\n");
    for c in &cells {
        let m = c.metrics();
        s.push_str(&format!("run\t{}\t{}\t{}\t{:.3}\t{:.3}\t{:.3}\t{:.3}\t{:016x}\n", c.world, c.seed, c.policy.name(), m[0], m[1], m[2], m[3], c.digest));
    }
    s.push_str("mean\tworld\tpolicy\tj\tj_measured\tlapse_f\tswitches_day\tlapse_w_charged\tlapse_f_charged\tunmet_att\trefusal_pts\tswitch_pts\trefusals_day\n");
    for w in &a.worlds {
        for p in &a.policies {
            let mine: Vec<&Cell> = cells.iter().filter(|c| c.world == w.name && c.policy == *p).collect();
            let avg = |f: &dyn Fn(&Cell) -> f64| mine.iter().map(|c| f(c)).sum::<f64>() / mine.len().max(1) as f64;
            let m: Vec<f64> = (0..METRICS.len()).map(|k| avg(&|c| c.metrics()[k])).collect();
            let of = [avg(&|c| 100.0 * c.sum.lapse_w_charged), avg(&|c| 100.0 * c.sum.lapse_f_charged), avg(&|c| 100.0 * c.sum.unmet_att), avg(&|c| 100.0 * c.sum.refusal_cost), avg(&|c| 100.0 * c.sum.switch_cost), avg(&|c| f64::from(c.sum.refusals) / c.days)];
            let row: Vec<String> = m.into_iter().chain(of).map(|x| format!("{x:.3}")).collect();
            s.push_str(&format!("mean\t{}\t{}\t{}\n", w.name, p.name(), row.join("\t")));
        }
    }
    let mut all = true;
    for p in a.policies.iter().filter(|p| **p != Kind::Today) {
        let vs = gauge::verdicts(&cells, *p);
        let passed = vs.iter().filter(|v| v.1.passes()).count();
        all &= passed == vs.len();
        for (w, v) in &vs {
            let d: Vec<String> = METRICS.iter().zip(&v.diffs).map(|(m, d)| format!("{m}={:+.3} [{:+.3},{:+.3}]", d.mean, d.lo, d.hi)).collect();
            // what the lapse metric cannot tell from room nobody was short of
            let charged: Vec<f64> = cells.iter().filter(|c| c.world == *w && c.policy == *p).filter_map(|c| cells.iter().find(|t| t.world == *w && t.seed == c.seed && t.policy == Kind::Today).map(|t| 100.0 * (c.sum.lapse_f_charged - t.sum.lapse_f_charged))).collect();
            let x = verdict::paired(&charged, &format!("{w}/{}/lapse_f_charged", p.name()));
            let charged = format!("(lapse_f_charged={:+.3} [{:+.3},{:+.3}])", x.mean, x.lo, x.hi);
            let word = if v.passes() { "pass".to_string() } else { format!("fail: {}", v.fails().join(",")) };
            s.push_str(&format!("diff\t{w}\t{}-today\t{}\t{charged}\t{word}\n", p.name(), d.join("\t")));
        }
        s.push_str(&format!("verdict {}: {passed}/{} worlds pass\n", p.name(), vs.len()));
    }
    Ok((all, s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worlds_refuses_a_check_that_would_measure_nothing() {
        let with = |v: &[&str]| parse(&["--fit", "x"].iter().chain(v).map(|s| s.to_string()).collect::<Vec<_>>());
        for bad in [&["--weeks", "4", "--warmup", "4"][..], &["--weeks", "0"], &["--seeds", "5"], &["--seeds", "0"], &["--policies", "today"], &["--policies", "today,today"]] {
            assert!(with(bad).is_err(), "{bad:?}");
        }
        let a = with(&["--policies", "v5", "--seeds", "6"]).unwrap();
        assert_eq!(a.policies, vec![Kind::Today, Kind::V5]);
    }
}
