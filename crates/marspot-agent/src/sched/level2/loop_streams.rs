//! One seed's week run again on other streams of the reading error: the
//! demand, the rests and the accounts stay as the seed drew them, only
//! the point each reading is off by changes.  Stream 0 is the seed's
//! own run.  Today's rule and the planner read the same stream.
//!
//! Every week is run on `FIRST` streams; a week is run on all `STREAMS`
//! only where those leave the planner within four standard errors of
//! today's rule, the weeks whose verdict the extra streams can change.
//! The rest are decided by a margin no draw of 16 more streams closes,
//! and running them would double the test's time.

use super::loop_kinds::World;
use super::loop_run::READ_SALT;
use super::loop_world::{Policy, run_in};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Streams for a week whose verdict is close.
pub(super) const STREAMS: u64 = 24;
/// Streams for every week.
pub(super) const FIRST: u64 = 8;

/// Mean and standard error of the mean.
pub(super) fn mean_se(d: &[f64]) -> (f64, f64) {
    let n = d.len() as f64;
    let m = d.iter().sum::<f64>() / n;
    (m, (d.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / (n - 1.0) / n).sqrt())
}

fn diff(runs: &[(usize, usize)]) -> (f64, f64) {
    mean_se(&runs.iter().map(|&(t, p)| p as f64 - t as f64).collect::<Vec<_>>())
}

/// Per seed, today's refusals and the planner's on each stream run.
pub(super) fn refusals(seeds: std::ops::Range<u64>, today: Policy, planner: Policy) -> Vec<Vec<(usize, usize)>> {
    let mut weeks = run(&seeds.clone().map(|k| (k, 0..FIRST)).collect::<Vec<_>>(), today, planner);
    let close: Vec<usize> = (0..weeks.len()).filter(|&k| { let (d, se) = diff(&weeks[k]); d + 4.0 * se > 0.0 }).collect();
    let more = run(&close.iter().map(|&k| (seeds.start + k as u64, FIRST..STREAMS)).collect::<Vec<_>>(), today, planner);
    for (k, m) in close.into_iter().zip(more) {
        weeks[k].extend(m);
    }
    weeks
}

/// Each `(seed, streams)` under both rules, the runs spread over the
/// machine's cores.
fn run(cells: &[(u64, std::ops::Range<u64>)], today: Policy, planner: Policy) -> Vec<Vec<(usize, usize)>> {
    let jobs: Vec<(usize, u64, u64, bool)> = cells.iter().enumerate().flat_map(|(c, (k, s))| s.clone().flat_map(move |s| [(c, *k, s, false), (c, *k, s, true)])).collect();
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let done: Vec<(usize, usize)> = std::thread::scope(|sc| {
        let h: Vec<_> = (0..threads)
            .map(|_| {
                sc.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(&(_, k, s, p)) = jobs.get(i) else { break out };
                        READ_SALT.set(s);
                        out.push((i, run_in(k, if p { planner } else { today }, World::BASE).refusals));
                    }
                })
            })
            .collect();
        h.into_iter().flat_map(|h| h.join().expect("a week ran")).collect()
    });
    let mut by = vec![0; jobs.len()];
    for (i, r) in done {
        by[i] = r;
    }
    let mut out = vec![Vec::new(); cells.len()];
    for (j, pair) in jobs.chunks(2).zip(by.chunks(2)) {
        out[j[0].0].push((pair[0], pair[1]));
    }
    out
}

/// The standard error of each week's difference on its first 12 streams
/// beside its 24: whether 12 streams would read the bar as well.
#[test]
#[ignore = "diagnosis: twenty weeks on 24 streams each; run with --release -- --ignored"]
fn diag_streams_twelve_against_twenty_four() {
    let w = run(&(1000..1020).map(|k| (k, 0..STREAMS)).collect::<Vec<_>>(), Policy::Today { bias: 1.0 }, Policy::Planner { bias: 1.0, short: 1.0, shell: false });
    for (k, r) in w.iter().enumerate() {
        let ((d8, s8), (d12, s12), (d24, s24)) = (diff(&r[..8]), diff(&r[..12]), diff(r));
        println!("STREAMS week {}: 8 {d8:+.2} se {s8:.2}; 12 {d12:+.2} se {s12:.2}; 24 {d24:+.2} se {s24:.2}", k + 1);
    }
}
