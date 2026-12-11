//! The replay's readings over the window delays, per tier and cut, and
//! the rule each bar is read by.

use super::ens::{Ens, SEEDS, SPAN_S, TIERS, bars, ensemble, over, stat};

fn print_bars(e: &Ens) {
    for bar in bars(e.tier) {
        bar(e);
    }
}

/// Every reading of today's rule, the undelayed planner and 64 seeds,
/// per tier and cut, and every bar over the first sixteen seeds
/// (`ENSBAR`) and over all 64 (`ENSBAR64`).
#[test]
#[ignore = "a report: 264 replays of the records, a tier's 66 a thread each"]
fn sched_replay_window_delay_report() {
    // the harness prints the test's name on the first line of its output
    println!("ENSREPORT seeds=64 span_s={SPAN_S}");
    for (tier, lim, hold) in TIERS {
        let e = ensemble(tier, lim, hold, 64, true);
        for l in e.lines() {
            println!("{l}");
        }
        print_bars(&e.first(SEEDS as usize, "ENSBAR"));
        print_bars(&e.first(64, "ENSBAR64"));
    }
}

/// The rows a patch is paired against develop on: today's rule and the
/// sixteen seeds, per tier and cut.
#[test]
#[ignore = "a report: 68 replays of the records, a tier's 17 a thread each"]
fn sched_replay_window_delay_rows() {
    println!("ENSREPORT seeds={SEEDS} span_s={SPAN_S}");
    for (tier, lim, hold) in TIERS {
        for l in ensemble(tier, lim, hold, SEEDS, false).lines() {
            println!("{l}");
        }
    }
}

#[test]
fn sched_replay_a_bar_passes_on_a_mean_within_its_limit() {
    assert!(over("T", "x", 0, &[1.0, 2.0, 3.0], 1.5).is_some(), "a mean above its limit");
    assert!(over("T", "x", 0, &[1.0, 2.0, 3.0], 2.0).is_none(), "a mean at its limit");
    assert!(over("T", "x", 0, &[1.0, 2.0, 30.0], 12.0).is_none(), "a mean below its limit, one seed above it");
    assert!(over("T", "x", 0, &[2.0, 2.0], 2.0 - 1e-10).is_none(), "within float noise");
}

#[test]
fn sched_replay_the_seeds_read_as_min_median_max_mean_and_its_error() {
    let (min, med, max, mean, se) = stat(&[3.0, 1.0, 2.0]);
    assert_eq!((min, med, max, mean), (1.0, 2.0, 3.0, 2.0));
    assert!((se - (1.0f64 / 3.0).sqrt()).abs() < 1e-12, "{se}");
    let (_, med, _, _, _) = stat(&[4.0, 1.0, 3.0, 2.0]);
    assert_eq!(med, 2.5);
    assert_eq!(stat(&[5.0, 5.0]).4, 0.0);
}
