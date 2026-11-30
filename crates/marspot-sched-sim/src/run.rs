//! `sched-sim run`: one policy against one world or trace for one seed,
//! printed as each counted week's J terms, their sum and the digest.
//!
//! `sched-sim run --policy today|planner (--world <name> | --trace <file>…)
//! [--seed <n>] [--weeks <n>] [--warmup <n>] [--profile steady|balanced|full]
//! [--dense]`

use std::path::PathBuf;
use std::time::Instant;

use marspot_agent::sched::level2::objective::Params;
use marspot_agent::sched::level2::{Limits, Profile};
use marspot_agent::sched::sim::{self, Config, Kind, Terms, world};
use marspot_agent::sched::switch_cost::{Fit, Shares};

pub struct Args {
    pub policy: Kind,
    pub world: Option<String>,
    pub traces: Vec<PathBuf>,
    pub seed: u64,
    pub weeks: usize,
    pub warmup: Option<usize>,
    pub profile: Profile,
    pub dense: bool,
}

pub fn parse(args: &[String]) -> Result<Args, String> {
    let mut a = Args { policy: Kind::Today, world: None, traces: Vec::new(), seed: 1, weeks: 40, warmup: None, profile: Profile::Steady, dense: false };
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        if flag == "--dense" {
            a.dense = true;
            continue;
        }
        let v = it.next().ok_or_else(|| format!("{flag} needs a value"))?;
        let n = || v.parse::<u64>().map_err(|_| format!("{flag}: not a number: {v}"));
        match flag.as_str() {
            "--policy" => a.policy = Kind::parse(v).ok_or_else(|| format!("no policy {v}"))?,
            "--world" => a.world = Some(v.clone()),
            "--trace" => a.traces.push(PathBuf::from(v)),
            "--seed" => a.seed = n()?,
            "--weeks" => a.weeks = n()? as usize,
            "--warmup" => a.warmup = Some(n()? as usize),
            "--profile" => a.profile = [Profile::Steady, Profile::Balanced, Profile::Full].into_iter().find(|p| p.word() == v).ok_or_else(|| format!("no profile {v}"))?,
            _ => return Err(format!("unknown flag {flag}")),
        }
    }
    if a.world.is_some() == !a.traces.is_empty() {
        return Err("give one of --world and --trace".into());
    }
    Ok(a)
}

/// The rewrite shares fitted from the trace's samples by context where
/// every bucket has enough, else one fit over all of them.
fn shares(s: &sim::Script) -> Option<[Shares; 4]> {
    let fits = marspot_agent::sched::switch_cost::by_length(&s.samples);
    let each: Option<Vec<Shares>> = fits.iter().map(Fit::measured).collect();
    if let Some(v) = each {
        return Some([v[0], v[1], v[2], v[3]]);
    }
    let mut all = Fit::default();
    s.samples.iter().for_each(|x| all.add(x));
    all.measured().map(|x| [x; 4])
}

pub fn run(a: &Args) -> Result<String, String> {
    let (script, name, warmup) = match &a.world {
        Some(w) => {
            let def = world::named(w).ok_or_else(|| format!("no world {w}"))?;
            (world::generate(def, a.seed, a.weeks), def.name.to_string(), a.warmup.unwrap_or(1))
        }
        None => {
            let mut text = String::new();
            for p in &a.traces {
                text.push_str(&std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))?);
                text.push('\n');
            }
            (sim::trace::read(&text, "claude")?, "trace".to_string(), a.warmup.unwrap_or(0))
        }
    };
    let mut cfg = Config::new(&script, a.policy, &name, a.seed);
    cfg.params = Params::of(a.profile);
    cfg.limits = Limits::of(a.profile);
    cfg.warmup = warmup;
    cfg.dense = a.dense;
    cfg.shares = shares(&script);
    let t0 = Instant::now();
    let o = sim::run(&cfg);
    let secs = t0.elapsed().as_secs_f64();
    let mut s = format!("policy={} world={name} seed={} weeks={} counted={} profile={}\n", a.policy.name(), a.seed, script.end as f64 / 604_800.0, o.weeks.len(), a.profile.word());
    s.push_str("week\tlapse_w\tlapse_f\tlapse_w_chg\tlapse_f_chg\tunmet\tunmet_att\trefusals\trefusal_pts\tswitches\tswitch_pts\tcredits_pts\ttotal_pts\n");
    for (k, w) in o.weeks.iter().enumerate() {
        s.push_str(&row(&(k + warmup).to_string(), w));
    }
    s.push_str(&row("sum", &o.sum));
    let days = o.weeks.len().max(1) as f64 * 7.0;
    s.push_str(&format!("switches_per_day={:.2} refusals_per_week={:.2}\n", f64::from(o.sum.switches) / days, f64::from(o.sum.refusals) * 7.0 / days));
    s.push_str(&format!("digest={:016x} lines={} passes={} searches={} events={} wall_s={secs:.3} policy_s={:.3}\n", o.digest, o.log.len(), o.passes, o.searches, o.events, o.policy_s));
    let weeks = script.end as f64 / 604_800.0;
    s.push_str(&format!("per_week_s={:.4} engine_per_week_s={:.4}\n", secs / weeks, (secs - o.policy_s) / weeks));
    Ok(s)
}

fn row(k: &str, w: &Terms) -> String {
    let p = |x: f64| format!("{:.3}", 100.0 * x);
    format!(
        "{k}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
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
        p(w.total)
    )
}
