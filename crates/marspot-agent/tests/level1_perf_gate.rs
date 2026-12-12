//! What level 1 costs, held to the budgets in `BUDGETS.md` in a release
//! build: at 8 and 16 accounts, with and without stored resets, one
//! scenario at a time, the three together, and the whole class plan the
//! shell works out when an input changes (the reserve plan and the three
//! scenarios).  Timed on the core (the thread's CPU time).

use marspot_agent::quota::Quant;
use marspot_agent::sched::level1::{Band, Offer, World, plan, plan_in, scenario, scenarios};
use marspot_agent::sched::reset::{Supply, WeekCut};
use std::hint::black_box;
use std::time::Duration;

#[path = "../../../tests/support/on_core.rs"]
mod on_core;
use on_core::OnCore;

/// The three scenarios together, release.  Three times the largest P95
/// measured on mini2.
const THREE_BUDGET: Duration = Duration::from_micros(9_112);
/// The whole class plan, release.  Three times the largest P95 measured
/// on mini2.
const WHOLE_BUDGET: Duration = Duration::from_micros(12_319);

/// Today's fleet demand, `[restricted, plain]` weeks an hour.
const DEMAND: [f64; 2] = [0.0475, 0.043];

/// `n` accounts with renewals spread over the week, a quarter of them
/// inside the day, windows from spent to full.
fn accounts(n: u8) -> Vec<Quant> {
    (0..n)
        .map(|i| {
            let k = f64::from(i);
            let t = if i % 4 == 0 { 3.0 + 5.0 * k / 4.0 } else { 24.0 + (k * 37.0) % 140.0 };
            let r = 0.05 + (k * 0.13) % 0.9;
            let f = 0.528 * ((k * 0.29) % 1.0);
            Quant { id: i + 1, r, f, t, tf: t, open: i % 7 != 6, stale: false, window_unread: false, five: None }
        })
        .collect()
}

fn window_reset() -> Supply {
    Supply { week: false, window: true, gives_back_week: true, week_cut: WeekCut::Nothing, moves_week: false, requires_limit: true, starts_h: 0.0, ends_h: None, left: 1, usable_below_left: None }
}

fn p95(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() * 95 / 100]
}

fn timed(samples: usize, mut f: impl FnMut()) -> Duration {
    let warm = if samples > 5 { 3 } else { 0 };
    let mut v = Vec::with_capacity(samples);
    for _ in 0..samples + warm {
        let t = OnCore::now();
        f();
        v.push(t.elapsed());
    }
    p95(v.split_off(warm))
}

/// A release budget is held only in a release build, on macOS arm64, off
/// a hosted CI runner.
fn within(what: &str, p: Duration, budget: Duration) {
    if cfg!(debug_assertions) || std::env::var_os("CI").is_some() || !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        println!("{what}: {p:?} against {budget:?} not held here");
        return;
    }
    assert!(p < budget, "{what}: P95 {p:?} over {budget:?}");
}

#[test]
fn sched_level1_release_perf_gate() {
    let samples = if cfg!(debug_assertions) { 2 } else { 40 };
    let buckets = [0.03, 0.05, 0.04, 0.07, 0.06, 0.02, 0.05, 0.08, 0.04, 0.03];
    let band = Band::DEFAULT;
    for n in [8u8, 16] {
        let a = accounts(n);
        for resets in [false, true] {
            let offers: Vec<Offer> = if resets { a.iter().take(4).map(|q| Offer { account: q.id, supply: window_reset() }).collect() } else { Vec::new() };
            let w = World { accounts: &a, window_full: 0.528, demand: DEMAND, prudent: 0.08, buckets: &buckets, offers: &offers, closures: &[], last_pi: None };
            let reserve = timed(samples, || {
                black_box(plan(black_box(&w)));
            });
            let each = band.demand(DEMAND).map(|d| {
                timed(samples, || {
                    black_box(scenario(black_box(&w), d));
                })
            });
            let three = timed(samples, || {
                black_box(scenarios(black_box(&w), band));
            });
            let whole = timed(samples, || {
                black_box(plan_in(black_box(&w), band));
            });
            println!(
                "sched level1 P95 on the core, {n} accounts, resets {resets}: reserve plan {reserve:?}, low {:?}, middle {:?}, high {:?}, three {three:?}, whole {whole:?}",
                each[0], each[1], each[2]
            );
            within(&format!("sched level1 three scenarios ({n} accounts, resets {resets})"), three, THREE_BUDGET);
            within(&format!("sched level1 whole plan ({n} accounts, resets {resets})"), whole, WHOLE_BUDGET);
        }
    }
}
