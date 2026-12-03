//! The world check on a tiny world: seeds paired, the verdict's interval.

use super::gauge::{Cell, Spec, run, verdicts};
use super::gen_run_tests::made_up_fit;
use super::verdict::{Verdict, paired};
use super::{Kind, world};
use crate::sched::level2::objective::Params;
use crate::sched::level2::{Limits, Profile};

fn spec(fit: &super::r#gen::Fit, threads: usize) -> Spec<'_> {
    let worlds = vec![world::world("base").unwrap(), world::world("slack").unwrap()];
    Spec { fit, worlds, seeds: vec![1, 2], noise: 0, weeks: 1, warmup: 0, policies: vec![Kind::Today], params: Params::of(Profile::Balanced), limits: Limits::of(Profile::Balanced), threads }
}

#[test]
fn sched_sim_world_check_cells_do_not_depend_on_the_threads() {
    let fit = made_up_fit();
    let (a, b) = (run(&spec(&fit, 1)).unwrap(), run(&spec(&fit, 4)).unwrap());
    assert_eq!(a.len(), 2 * 2);
    let key = |c: &Cell| (c.world, c.seed, c.policy.name(), c.digest);
    assert_eq!(a.iter().map(key).collect::<Vec<_>>(), b.iter().map(key).collect::<Vec<_>>());
    // the measured total is what a run priced at the measured costs comes to
    let fit2 = made_up_fit();
    let m = run(&Spec { params: Params::MEASURED, ..spec(&fit2, 4) }).unwrap();
    assert!(a.iter().zip(&m).all(|(x, y)| (x.sum.total_measured() - y.sum.total).abs() < 1e-9));
    // today's rule against itself: every seed the same path, every difference
    // nothing, and two seeds too few to pass on
    for (w, v) in verdicts(&a, Kind::Today) {
        assert_eq!(v.fails(), vec!["seeds"], "{w}: {v:?}");
        assert!(v.diffs.iter().all(|d| d.mean == 0.0 && d.lo == 0.0 && d.hi == 0.0), "{w}: {v:?}");
    }
}

#[test]
fn sched_sim_world_check_noise_changes_the_run_and_not_its_demand() {
    let fit = made_up_fit();
    let (a, b) = (run(&spec(&fit, 2)).unwrap(), run(&Spec { noise: 1 << 32, ..spec(&fit, 2) }).unwrap());
    assert!(a.iter().zip(&b).all(|(x, y)| x.seed == y.seed) && a.iter().zip(&b).any(|(x, y)| x.digest != y.digest));
    assert!(a.iter().zip(&b).all(|(x, y)| (x.sum.pane_h - y.sum.pane_h).abs() < 1e-6), "the same panes open as long");
}

#[test]
fn sched_sim_world_check_interval_holds_the_mean_and_fails_above_zero() {
    let d = [-3.0, -1.0, -2.0, -4.0, 0.5];
    let x = paired(&d, "w/p/j");
    assert!(x.lo <= x.mean && x.mean <= x.hi && x.lo >= -4.0 && x.hi <= 0.5, "{x:?}");
    assert_eq!(x, paired(&d, "w/p/j"), "the same key resamples the same way");
    let better = [([1.0, 1.0, 0.0, 1.0], [2.0, 1.0, 0.0, 1.0]), ([1.0, 1.0, 0.0, 0.5], [3.0, 2.0, 0.0, 1.0])];
    assert!(Verdict::of("w", "p", &better.repeat(3)).passes(), "{better:?}");
    assert_eq!(Verdict::of("w", "p", &better.repeat(2)).fails(), vec!["seeds"]);
    assert_eq!(Verdict::of("w", "p", &[]).fails(), vec!["seeds"], "nothing measured is no pass");
    let worse = [([1.0, 1.0, 2.0, 1.0], [2.0, 2.0, 0.0, 1.0]), ([1.0, 1.0, 1.0, 1.0], [3.0, 3.0, 0.0, 1.0])];
    assert_eq!(Verdict::of("w", "p", &worse.repeat(3)).fails(), vec!["lapse_f"]);
}

/// A fit that starts off the hour: the script runs some minutes past its
/// last full week, which is no week more to divide by.
#[test]
fn sched_sim_world_check_rates_are_over_the_time_counted() {
    let mut fit = made_up_fit();
    fit.start += 1234;
    let base = world::world("base").unwrap();
    let end = super::script(base, Some(&fit), 1, 2).unwrap().end;
    assert!(end > 2 * 604_800 && end < 2 * 604_800 + 3600, "{end}");
    let two = Spec { worlds: vec![base], seeds: vec![1], weeks: 2, warmup: 1, ..spec(&fit, 1) };
    let c = run(&two).unwrap().remove(0);
    assert!((c.days - (end - 604_800) as f64 / 86_400.0).abs() < 1e-9 && c.days < 7.05, "{}", c.days);
    assert!((c.metrics()[3] - f64::from(c.sum.switches) / c.days).abs() < 1e-12);
    for warmup in [2, 3] {
        assert!(run(&Spec { worlds: vec![base], weeks: 2, warmup, ..spec(&fit, 1) }).is_err(), "nothing counted");
    }
}

/// Every refusal and switch is listed with what it was charged.
#[test]
fn sched_sim_charges_add_up_to_the_refusals_and_switches_of_a_run() {
    let fit = made_up_fit();
    let base = world::world("base").unwrap();
    let script = super::script(base, Some(&fit), 1, 2).unwrap();
    let mut c = super::Config::of_world(&script, Kind::Today, base, 1);
    c.params = Params::of(Profile::Balanced);
    let mut listed = Vec::new();
    for warmup in [0, 1] {
        c.warmup = warmup;
        let o = super::run(&c);
        let of = |switch: bool| o.charges.iter().filter(move |c| c.switch == switch);
        assert_eq!((of(false).count(), of(true).count()), (o.sum.refusals as usize, o.sum.switches as usize), "warmup {warmup}");
        assert!(o.sum.refusals > 0, "{:?}", o.sum);
        assert!((of(false).map(|c| c.cost).sum::<f64>() - o.sum.refusal_cost).abs() < 1e-9);
        assert!((of(true).map(|c| c.cost).sum::<f64>() - o.sum.switch_cost).abs() < 1e-9);
        listed.push((of(false).count(), of(true).count()));
    }
    assert!(listed[0].1 > 0 && listed[1].0 < listed[0].0 && listed[1].1 < listed[0].1, "the week left out had some of each: {listed:?}");
}
