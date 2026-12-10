//! Check B: the planner driving both weeks of a run against today's
//! rule driving both, both weeks counted, paired on forty seeds in each
//! world.
//!
//! A week's figures come from two runs on the same draws: one counted
//! from the start, one from the second week on; the first week is their
//! difference.  Counts are exact that way; a charged lapse is matched
//! against short demand of either week, so the split of J between the
//! weeks is the second week's own J and what both weeks add to it.
//!
//! The pass rule, per world: J with the lapse term over both weeks no
//! worse than today's by more than two standard errors of the paired
//! difference; in each week refusals no more than today's plus two
//! standard errors; in each week the switches the fleet's limit counts
//! no more than its cap a day in any seed-week, and all switches at a
//! rest no more than today's rule's on the same seeds.  It is asserted
//! for the base world and printed for every world.

use super::Limits;
use super::loop_kinds::World;
use super::loop_world::{Policy, WEEK, Week, Weeks, run_weeks};

const TODAY: Policy = Policy::Today { bias: 1.0 };
const PLANNER: Policy = Policy::Planner { bias: 1.0, short: 1.0, shell: false };
const PARTS: [&str; 6] = ["J", "J bare", "lapse pts", "refusals", "switches", "counted"];

fn parts(w: &Week) -> [f64; 6] {
    [100.0 * w.total, 100.0 * w.total_bare, 100.0 * w.lapse_w, w.refusals as f64, w.switches as f64, w.counted as f64]
}

/// Mean and standard error of the mean.
fn mean_se(d: &[f64]) -> (f64, f64) {
    let n = d.len() as f64;
    let m = d.iter().sum::<f64>() / n;
    (m, (d.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / (n - 1.0) / n).sqrt())
}

/// Per seed, `[week 1, week 2, both]` of today's rule and the planner.
fn runs(world: World, seeds: &[u64]) -> Vec<[[[f64; 6]; 3]; 2]> {
    std::thread::scope(|s| {
        let h: Vec<_> = seeds
            .iter()
            .map(|&k| {
                s.spawn(move || {
                    [TODAY, PLANNER].map(|p| {
                        let both = parts(&run_weeks(k, Weeks { drive: [p; 2], from: 0 }, world));
                        let second = parts(&run_weeks(k, Weeks { drive: [p; 2], from: WEEK }, world));
                        [std::array::from_fn(|i| both[i] - second[i]), second, both]
                    })
                })
            })
            .collect();
        h.into_iter().map(|h| h.join().expect("a run ran")).collect()
    })
}

/// The world's table and whether it passes.
fn check(world: World, seeds: &[u64]) -> bool {
    let rows = runs(world, seeds);
    let cap = 7.0 * Limits::STEADY.fleet_per_day as f64;
    let mut pass = true;
    for (wk, name) in ["week 1", "week 2", "both"].iter().enumerate() {
        let mut line = format!("CHECKB {} {name}:", world.name);
        for (i, part) in PARTS.iter().enumerate() {
            let t: Vec<f64> = rows.iter().map(|r| r[0][wk][i]).collect();
            let p: Vec<f64> = rows.iter().map(|r| r[1][wk][i]).collect();
            let d: Vec<f64> = t.iter().zip(&p).map(|(t, p)| p - t).collect();
            let (dm, se) = mean_se(&d);
            line += &format!(" {part} today {:.3} planner {:.3} diff {dm:+.3} (se {se:.3});", mean_se(&t).0, mean_se(&p).0);
            let bar = match (wk, *part) {
                (2, "J") => Some(dm <= 2.0 * se),
                (0 | 1, "refusals") => Some(dm <= 2.0 * se),
                (0 | 1, "switches") => Some(dm <= 0.0),
                (0 | 1, "counted") => Some(p.iter().all(|x| *x <= cap)),
                _ => None,
            };
            if let Some(ok) = bar {
                line += if ok { " [bar holds]" } else { " [bar FAILS]" };
                pass &= ok;
            }
        }
        let most = rows.iter().map(|r| r[1][wk][5]).fold(0.0, f64::max);
        println!("{line} most counted in a seed-week {most:.0} (cap {cap:.0} a week)");
    }
    println!("CHECKB {}: {}", world.name, if pass { "PASS" } else { "FAIL" });
    pass
}

#[test]
#[ignore = "160 two-week runs per world; run with --release -- --ignored"]
fn sched_level2_closed_loop_check_b() {
    let seeds: Vec<u64> = (1000..1020).chain(7000..7020).collect();
    let mut all = true;
    for world in [World::OLD, World::BASE, World::PURE, World::SLACK] {
        all &= check(world, &seeds);
    }
    assert!(all, "check B fails: see the CHECKB lines");
}
