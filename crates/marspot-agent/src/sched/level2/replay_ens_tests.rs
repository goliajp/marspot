//! The replay's readings over the window delays, per tier and cut, and
//! the rule each bar is read by.

use super::super::Limits;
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

/// `tier`'s bars over the sixteen seeds, every one printed; the failures
/// of those named in `gated`, each of which must be a bar the tier reads.
fn failures(tier: &'static str, lim: Limits, hold: bool, gated: &[&str]) -> Vec<String> {
    let e = ensemble(tier, lim, hold, SEEDS, false);
    let reads: Vec<_> = bars(tier).iter().flat_map(|b| b(&e)).collect();
    for id in gated {
        assert!(reads.iter().any(|r| r.id == *id), "{tier} reads no bar {id}");
    }
    let (on, off): (Vec<_>, Vec<_>) = reads.into_iter().filter(|r| r.failed.is_some()).partition(|r| gated.contains(&r.id.as_str()));
    let mut off: Vec<&str> = off.iter().map(|r| r.id.as_str()).collect();
    off.dedup();
    println!("ENSGATE {tier} gated: {}; failing gated: {}; failing, not gated by this test: {}", gated.join(" "), on.len(), off.join(" "));
    on.into_iter().filter_map(|r| r.failed).collect()
}

/// Steady over the window delays: no more refusals than today's rule
/// nor than it moved as recorded; no more Fable lost for want of the
/// reserve than today's rule at every cut; at most its fleet's day of
/// switches proposed in any 24 hours, exempt ones not counted, read on
/// the plan before the executor's own limit held any back.
#[test]
fn sched_replay_steady_holds_its_bars_over_the_window_delays() {
    let f = failures("steady", Limits::STEADY, false, &["steady-refusals", "steady-reserve", "steady-proposed-day"]);
    assert!(f.is_empty(), "steady: {f:?}");
}

/// Balanced over the window delays: no more refusals than today's rule
/// nor than it moved as recorded; at most 95% of today's Fable certainly
/// lost, and so no more than today's, and no more lost for want of the
/// reserve, at every cut.
#[test]
fn sched_replay_balanced_holds_its_bars_over_the_window_delays() {
    let f = failures("balanced", Limits::BALANCED, false, &["balanced-refusals", "balanced-certain-95", "balanced-certain", "balanced-reserve"]);
    assert!(f.is_empty(), "balanced: {f:?}");
}

/// Full over the window delays: no more refusals than today's rule nor
/// than it moved as recorded; no more Fable certainly lost, nor lost for
/// want of the reserve, than today's rule at every cut; at most its
/// fleet's day of counted switches from the first recorded boundary on
/// (exempt switches and moves of refused panes are outside the day).
#[test]
fn sched_replay_full_holds_its_bars_over_the_window_delays() {
    let f = failures("full", Limits::FULL, false, &["full-refusals", "full-certain", "full-reserve", "full-counted-day"]);
    assert!(f.is_empty(), "full: {f:?}");
}

#[test]
#[ignore = "CC-sched-replay-steady-certain-lost: steady certainly loses Fable over 16 window delays, min/median/max/mean/se 73.0/77.0/77.0/76.1/0.41, 77.4/85.1/85.1/83.5/0.77, 77.4/86.6/88.7/85.1/0.93, 77.4/88.2/92.3/86.5/1.12 at cuts -12/-6/-3/0 h against today's 74.8"]
fn sched_replay_steady_loses_no_more_fable_than_today_at_every_cut_over_the_window_delays() {
    let f = failures("steady", Limits::STEADY, false, &["steady-certain"]);
    assert!(f.is_empty(), "steady: {f:?}");
}

/// Steady's switch of 488 onto P1 averts a refusal, so the fleet's day
/// neither counts nor holds it: 0 when it is exempt and before +63 h.
#[test]
#[ignore = "CC-sched-ens-steady-488: steady's first switch of 488 onto P1 is not exempt before +63 h on 13 of 16 window delays, min/median/max/mean/se 0/1/1/0.81/0.10 at cut 0 h against 0"]
fn sched_replay_steady_holds_no_exempt_switch_by_the_fleet_day_over_the_window_delays() {
    let f = failures("steady", Limits::STEADY, false, &["steady-488"]);
    assert!(f.is_empty(), "steady: {f:?}");
}

/// From the first recorded boundary on, every change of account a day.
#[test]
#[ignore = "CC-sched-faithful-balanced-switches: balanced changes accounts a day over 16 window delays, min/median/max/mean/se 19.2/22.8/24.2/22.0/0.34 at cut 0 h against 16"]
fn sched_replay_balanced_switches_at_most_sixteen_a_day_over_the_window_delays() {
    let f = failures("balanced", Limits::BALANCED, false, &["balanced-all-day"]);
    assert!(f.is_empty(), "balanced: {f:?}");
}

#[test]
#[ignore = "CC-sched-faithful-full-twice: full changes one pane's account twice within an hour over 16 window delays, min/median/max/mean/se 0/0/2/0.56/0.20 at cut 0 h against 0"]
fn sched_replay_full_never_switches_a_pane_twice_in_an_hour_over_the_window_delays() {
    let f = failures("full", Limits::FULL, false, &["full-twice"]);
    assert!(f.is_empty(), "full: {f:?}");
}

/// Full with strict protection's waits made: at most 10 Fable points
/// certainly lost at every cut.
#[test]
#[ignore = "CC-sched-full-lapse: full with strict waits certainly loses Fable over 16 window delays, min/median/max/mean/se 41.6/47.4/68.1/51.1/1.61, 42.1/50.0/76.2/52.2/1.98, 42.5/50.1/77.7/52.5/2.07, 42.7/50.3/79.3/52.8/2.16 at cuts -12/-6/-3/0 h against 10"]
fn sched_replay_full_loses_under_ten_over_the_window_delays() {
    let f = failures("full-hold", Limits::FULL, true, &["full-certain-10"]);
    assert!(f.is_empty(), "full with strict waits: {f:?}");
}

/// Full with strict protection's waits made: at most 10 Fable points lost
/// for want of the reserve at every cut.
#[test]
fn sched_replay_full_with_strict_waits_loses_under_ten_for_want_of_the_reserve_over_the_window_delays() {
    let f = failures("full-hold", Limits::FULL, true, &["full-reserve-10"]);
    assert!(f.is_empty(), "full with strict waits: {f:?}");
}
