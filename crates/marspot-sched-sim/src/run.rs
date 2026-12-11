//! `sched-sim run`: one policy against one world or trace for one seed,
//! printed as each counted week's J terms, their sum and the digest.
//!
//! `sched-sim run --policy today|planner|value|v5 (--world <name> [--fit <trace>] |
//! --trace <file>… [--fit <trace>]) [--seed <n>] [--weeks <n>] [--warmup <n>]
//! [--profile steady|balanced|full] [--past-day <points>] [--dense] [--moves] [--measured] [--calib]
//! [--accounts]`
//!
//! `--moves`: each move a valuation made, every switch and refusal with
//! its price in J, and each renewal with the week and Fable window it left.
//!
//! `--calib`: v5's scenarios every half hour and what the run realized
//! over the day after (`calib_v5`); with `--moves` also the panes free to
//! move at each valuation and their best moves.
//!
//! `--accounts`: each account's stranded Fable window and the run's
//! switches and refusals as counts, for a run shorter than a week
//! (`strand_accts`).
//!
//! `--past-day`: the planner charges each switch past the fleet's day
//! this many points instead of never planning one (`Limits::past_day`).
//!
//! A generated world is drawn from the load fitted to `--fit` (a file or
//! a directory of day files); the old world needs none.  A replayed
//! trace's policy counts on resets at `--fit`'s rate, which should be
//! fitted to what came before the trace; on none without one.

use std::path::PathBuf;
use std::time::Instant;

use marspot_agent::sched::level2::objective::Params;
use marspot_agent::sched::level2::{Limits, Profile};
use marspot_agent::sched::sim::{self, Config, Kind, Terms, world};

pub struct Args {
    pub policy: Kind,
    pub world: Option<String>,
    pub traces: Vec<PathBuf>,
    pub fit: Option<PathBuf>,
    pub seed: u64,
    pub weeks: usize,
    pub warmup: Option<usize>,
    pub profile: Profile,
    pub dense: bool,
    /// Print each move a valuation made (`sim.value` lines).
    pub moves: bool,
    /// Price the run's switches and refusals at their measured costs
    /// alone (`Params::MEASURED`), not at the profile's charges.
    pub measured: bool,
    /// Print v5's predictions beside what the run realized.
    pub calib: bool,
    /// Print each account's stranded Fable window (`strand_accts`).
    pub accounts: bool,
    /// Points a switch past the fleet's day is charged; 0: none is made.
    pub past_day: f64,
    /// Give the accounts of a trace the five-hour windows its first
    /// readings show, and show them to the rules.
    pub fives: bool,
}

pub fn parse(args: &[String]) -> Result<Args, String> {
    let mut a = Args { policy: Kind::Today, world: None, traces: Vec::new(), fit: None, seed: 1, weeks: 40, warmup: None, profile: Profile::Steady, dense: false, moves: false, measured: false, calib: false, accounts: false, past_day: 0.0, fives: false };
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        if flag == "--dense" || flag == "--moves" || flag == "--measured" || flag == "--calib" || flag == "--accounts" || flag == "--fives" {
            a.fives |= flag == "--fives";
            a.calib |= flag == "--calib";
            a.accounts |= flag == "--accounts";
            a.dense |= flag == "--dense";
            a.moves |= flag == "--moves";
            a.measured |= flag == "--measured";
            continue;
        }
        let v = it.next().ok_or_else(|| format!("{flag} needs a value"))?;
        let n = || v.parse::<u64>().map_err(|_| format!("{flag}: not a number: {v}"));
        match flag.as_str() {
            "--policy" => a.policy = Kind::parse(v).ok_or_else(|| format!("no policy {v}"))?,
            "--world" => a.world = Some(v.clone()),
            "--trace" => a.traces.push(PathBuf::from(v)),
            "--fit" => a.fit = Some(PathBuf::from(v)),
            "--seed" => a.seed = n()?,
            "--weeks" => a.weeks = n()? as usize,
            "--warmup" => a.warmup = Some(n()? as usize),
            "--past-day" => a.past_day = v.parse::<f64>().ok().filter(|x| *x >= 0.0).ok_or_else(|| format!("{flag}: not a number of points: {v}"))?,
            "--profile" => a.profile = [Profile::Steady, Profile::Balanced, Profile::Full].into_iter().find(|p| p.word() == v).ok_or_else(|| format!("no profile {v}"))?,
            _ => return Err(format!("unknown flag {flag}")),
        }
    }
    if a.world.is_some() == !a.traces.is_empty() {
        return Err("give one of --world and --trace".into());
    }
    Ok(a)
}

/// The load fitted to `--fit`, if given.
fn fitted(a: &Args) -> Result<Option<sim::r#gen::Fit>, String> {
    let Some(p) = &a.fit else { return Ok(None) };
    let text = crate::genload::read_trace(p).map_err(|e| format!("{}: {e}", p.display()))?;
    sim::r#gen::fit(&text).map(Some).ok_or_else(|| format!("{}: no pane lines", p.display()))
}

pub fn run(a: &Args) -> Result<String, String> {
    let def = match &a.world {
        Some(w) => Some(world::world(w).ok_or_else(|| format!("no world {w}"))?),
        None => None,
    };
    let mut trace_text = String::new();
    let (script, name, warmup) = match def {
        Some(def) => (sim::script(def, fitted(a)?.as_ref(), a.seed, a.weeks as u32)?, def.name, a.warmup.unwrap_or(1)),
        None => {
            for p in &a.traces {
                trace_text.push_str(&std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?);
                trace_text.push('\n');
            }
            let mut s = sim::trace::read(&trace_text)?;
            if let Some(f) = fitted(a)? {
                s.resets_per_day = f.resets;
            }
            (s, "trace", a.warmup.unwrap_or(0))
        }
    };
    let mut cfg = match def {
        Some(def) => Config::of_world(&script, a.policy, def, a.seed),
        None => Config::new(&script, a.policy, name, a.seed),
    };
    let fives = if a.fives && def.is_none() { trace_fives(&trace_text, script.origin) } else { Vec::new() };
    cfg.fives = &fives;
    cfg.params = if a.measured { Params::MEASURED } else { Params::of(a.profile) };
    cfg.limits = Limits { past_day: a.past_day / 100.0, ..Limits::of(a.profile) };
    // a run may go on for minutes past its last whole week
    if warmup > 0 && warmup as i64 * sim::script::WEEK_S + 86_400 > script.end {
        return Err(format!("--warmup {warmup}: less than a day of the run is counted"));
    }
    cfg.warmup = warmup;
    cfg.dense = a.dense;
    cfg.probe = a.calib;
    cfg.shares = sim::gauge::shares(&script);
    let probes = if a.accounts { crate::strand_accts::probes(&script) } else { Vec::new() };
    cfg.probes = &probes;
    let t0 = Instant::now();
    let o = sim::run(&cfg);
    let secs = t0.elapsed().as_secs_f64();
    let mut s = format!("policy={} world={name} seed={} weeks={} counted_days={:.2} profile={} past_day={} measured={}\n", a.policy.name(), a.seed, script.end as f64 / 604_800.0, o.days, a.profile.word(), a.past_day, a.measured);
    if def.is_none() {
        let paths: Vec<&std::path::Path> = a.traces.iter().map(PathBuf::as_path).collect();
        s.push_str(&crate::days::line(&paths, &trace_text, crate::days::Form::Trace, None, (i64::MIN, i64::MAX)));
        s.push('\n');
    }
    s.push_str("week\tlapse_w\tlapse_f\tlapse_w_chg\tlapse_f_chg\tunmet\tunmet_att\trefusals\trefusal_pts\tswitches\tswitch_pts\tcredits_pts\ttotal_pts\tused_pts\tpanes\n");
    for (k, w) in o.weeks.iter().enumerate() {
        s.push_str(&row(&(k + warmup).to_string(), w));
    }
    s.push_str(&row("sum", &o.sum));
    let days = o.days;
    s.push_str(&format!("switches_per_day={:.2} refusals_per_week={:.2} stranded_fable_pts_per_day={:.2}\n", f64::from(o.sum.switches) / days, f64::from(o.sum.refusals) * 7.0 / days, 100.0 * o.sum.stranded / days));
    s.push_str(&format!("digest={:016x} lines={} passes={} searches={} events={} wall_s={secs:.3} policy_s={:.3}\n", o.digest, o.log.iter().filter(|l| l.1 != "sim.renew").count(), o.passes, o.searches, o.events, o.policy_s));
    let weeks = script.end as f64 / 604_800.0;
    s.push_str(&format!("per_week_s={:.4} engine_per_week_s={:.4}\n", secs / weeks, (secs - o.policy_s) / weeks));
    // use from outside this machine is estimated, not run: a world has none
    match sim::calibrate::external::of_trace(&trace_text) {
        Some(e) => e.last.iter().for_each(|(id, r)| s.push_str(&format!("{} (not in this run)\n", crate::calibrate::external(*id, Some(r))))),
        None => s.push_str("external: none in this run\n"),
    }
    let [fc, today, input, step, checks] = o.split.map(|x| x / weeks);
    if a.moves {
        o.log.iter().filter(|l| l.1 == "sim.value").for_each(|(t, _, l)| s.push_str(&format!("move t={t} {l}\n")));
        o.log.iter().filter(|l| l.1 == "sim.v5.target").for_each(|(t, _, l)| s.push_str(&format!("target t={t} {l}\n")));
        o.log.iter().filter(|l| l.1 == "sim.switch" || l.1 == "sim.refused" || l.1 == "sim.renew").for_each(|(t, k, l)| s.push_str(&format!("{} t={t} {l}\n", &k[4..])));
    }
    if a.moves {
        o.charges.iter().for_each(|c| s.push_str(&charge(c)));
        o.log.iter().filter(|l| l.1 == "sim.v5.free").for_each(|(t, _, l)| s.push_str(&format!("free t={t} {l}\n")));
    }
    if a.calib {
        s.push_str(&crate::calib_v5::lines(&script, &o));
    }
    if a.accounts {
        s.push_str(&crate::strand_accts::lines(&o));
        s.push_str(&format!("counts switches={} refusals={}\n", o.sum.switches, o.sum.refusals));
    }
    s.push_str(&format!("per_week_s forecast={fc:.4} today={today:.4} planner_input={input:.4} planner_step={step:.4} replayed_checks={checks:.4}\n"));
    Ok(s)
}

/// Each account's five-hour window at the first reading of the windowed
/// agent that names one, its end from `origin`.
fn trace_fives(text: &str, origin: i64) -> Vec<sim::five::Start> {
    let mut out: Vec<sim::five::Start> = Vec::new();
    for l in text.lines() {
        let mut f = l.splitn(3, '\t');
        let (Some(_), Some("read"), Some(kv)) = (f.next(), f.next(), f.next()) else { continue };
        let get = |k: &str| sim::trace::get(kv, k);
        if get("agent") != Some("claude") || get("src").is_some() {
            continue;
        }
        let id = get("acct").and_then(|a| a.strip_prefix('P')).and_then(|a| a.parse::<u8>().ok());
        let used = get("five").and_then(|x| x.parse::<f64>().ok());
        let renew = get("five_renews").and_then(|x| x.parse::<i64>().ok());
        if let (Some(id), Some(used), Some(renew)) = (id, used, renew)
            && !out.iter().any(|s| s.id == id)
        {
            out.push(sim::five::Start { id, used, renew: renew - origin });
        }
    }
    out
}

/// One refusal or switch: points, the speed points an hour.
fn charge(c: &sim::price::Charge) -> String {
    let what = if c.switch { "switch" } else { "refusal" };
    let class = if c.fable_main { "fable" } else { "other" };
    format!("charge t={} {what} sid={} on=P{} class={class} helper={} attended={} rewrite={:.3} rate={:.2} pts={:.3}\n", c.at, c.sid, c.on, u8::from(c.helper), u8::from(c.attended), 100.0 * c.rewrite, 100.0 * c.rate, 100.0 * c.cost)
}

fn row(k: &str, w: &Terms) -> String {
    let p = |x: f64| format!("{:.3}", 100.0 * x);
    format!(
        "{k}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:.1}\n",
        p(w.lapse_w),
        p(w.lapse_f),
        p(w.lapse_w_charged),
        p(w.lapse_f_charged),
        p(w.unmet),
        p(w.unmet_att),
        w.refusals,
        p(w.refusal_cost),
        w.switches,
        p(w.switch_cost),
        p(w.credits),
        p(w.total),
        p(w.used),
        w.pane_h / 168.0
    )
}
