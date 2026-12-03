//! The world check: every policy on every world for every seed, the
//! seeds run in parallel, each seed's script drawn once and run under
//! every policy (the same seed is the same demand path for all of
//! them), and each policy judged against today's rule by `verdict`.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::r#gen::Fit;
use super::verdict::{Row, Verdict};
use super::{Config, Kind, Terms, world};
use crate::sched::level2::Limits;
use crate::sched::level2::objective::Params;
use crate::sched::switch_cost::{self, Shares};

/// The rewrite shares fitted from the script's samples by context where
/// every bucket has enough, else one fit over all of them.
pub fn shares(s: &super::Script) -> Option<[Shares; 4]> {
    let fits = switch_cost::by_length(&s.samples);
    let each: Option<Vec<Shares>> = fits.iter().map(switch_cost::Fit::measured).collect();
    if let Some(v) = each {
        return Some([v[0], v[1], v[2], v[3]]);
    }
    let mut all = switch_cost::Fit::default();
    s.samples.iter().for_each(|x| all.add(x));
    all.measured().map(|x| [x; 4])
}

/// What is run: each world on each seed under each policy.
pub struct Spec<'a> {
    pub fit: &'a Fit,
    pub worlds: Vec<&'static world::World>,
    pub seeds: Vec<u64>,
    /// Added to each seed for the streams a run draws itself (reading
    /// errors, feed outages, which accounts are lost, the five-hour
    /// windows), not for its demand: 0 but for `self_check`.
    pub noise: u64,
    pub weeks: u32,
    /// Weeks run and not counted.
    pub warmup: usize,
    pub policies: Vec<Kind>,
    pub params: Params,
    pub limits: Limits,
    pub threads: usize,
}

/// One run's result.
#[derive(Clone, Debug)]
pub struct Cell {
    pub world: &'static str,
    pub seed: u64,
    pub policy: Kind,
    pub sum: Terms,
    pub days: f64,
    pub digest: u64,
}

impl Cell {
    /// The check's metrics (`verdict::METRICS`).
    pub fn metrics(&self) -> Row {
        [100.0 * self.sum.total, 100.0 * self.sum.total_measured(), 100.0 * self.sum.lapse_f, f64::from(self.sum.switches) / self.days]
    }
}

fn one(spec: &Spec, w: &'static world::World, seed: u64) -> Result<Vec<Cell>, String> {
    let script = super::script(w, Some(spec.fit), seed, spec.weeks)?;
    let sh = shares(&script);
    Ok(spec
        .policies
        .iter()
        .map(|&policy| {
            let mut c = Config::of_world(&script, policy, w, seed + spec.noise);
            c.params = spec.params;
            c.limits = spec.limits;
            c.shares = sh;
            c.warmup = spec.warmup;
            let o = super::run(&c);
            Cell { world: w.name, seed, policy, sum: o.sum, days: o.days, digest: o.digest }
        })
        .collect())
}

/// Every cell, ordered by world, seed and policy whatever the threads.
pub fn run(spec: &Spec) -> Result<Vec<Cell>, String> {
    if spec.warmup >= spec.weeks as usize {
        return Err(format!("{} weeks with {} of them warmup: none is counted", spec.weeks, spec.warmup));
    }
    let jobs: Vec<(&'static world::World, u64)> = spec.worlds.iter().flat_map(|w| spec.seeds.iter().map(move |s| (*w, *s))).collect();
    let next = AtomicUsize::new(0);
    let out: Mutex<Vec<(usize, Result<Vec<Cell>, String>)>> = Mutex::new(Vec::with_capacity(jobs.len()));
    std::thread::scope(|sc| {
        for _ in 0..spec.threads.clamp(1, jobs.len().max(1)) {
            sc.spawn(|| {
                loop {
                    let k = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&(w, seed)) = jobs.get(k) else { break };
                    let r = one(spec, w, seed);
                    out.lock().expect("no worker panics holding it").push((k, r));
                }
            });
        }
    });
    let mut done = out.into_inner().expect("no worker panics holding it");
    marspot_sort::by_key(&mut done, |x| x.0);
    let mut cells = Vec::new();
    for (_, r) in done {
        cells.extend(r?);
    }
    Ok(cells)
}

/// Each world's verdict on `policy` against today's rule, seeds paired.
pub fn verdicts(cells: &[Cell], policy: Kind) -> Vec<(&'static str, Verdict)> {
    let mut worlds: Vec<&'static str> = Vec::new();
    cells.iter().for_each(|c| {
        if !worlds.contains(&c.world) {
            worlds.push(c.world);
        }
    });
    worlds
        .into_iter()
        .map(|w| {
            let at = |seed: u64, k: Kind| cells.iter().find(|c| c.world == w && c.seed == seed && c.policy == k);
            let rows: Vec<(Row, Row)> = cells
                .iter()
                .filter(|c| c.world == w && c.policy == Kind::Today)
                .filter_map(|t| at(t.seed, policy).map(|p| (p.metrics(), t.metrics())))
                .collect();
            (w, Verdict::of(w, policy.name(), &rows))
        })
        .collect()
}
