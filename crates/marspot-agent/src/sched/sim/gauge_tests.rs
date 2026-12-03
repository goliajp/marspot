//! The world check on a tiny world: seeds paired, the verdict's interval.

use super::gauge::{Cell, Spec, run, verdicts};
use super::gen_run_tests::made_up_fit;
use super::verdict::{Verdict, paired};
use super::{Kind, world};
use crate::sched::level2::objective::Params;
use crate::sched::level2::{Limits, Profile};

fn spec(fit: &super::r#gen::Fit, threads: usize) -> Spec<'_> {
    let worlds = vec![world::world("base").unwrap(), world::world("slack").unwrap()];
    Spec { fit, worlds, seeds: vec![1, 2], weeks: 1, warmup: 0, policies: vec![Kind::Today], params: Params::of(Profile::Balanced), limits: Limits::of(Profile::Balanced), threads }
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
    // today's rule against itself: every seed the same path, every difference nothing
    for (w, v) in verdicts(&a, Kind::Today) {
        assert!(v.passes(), "{w}: {v:?}");
        assert!(v.diffs.iter().all(|d| d.mean == 0.0 && d.lo == 0.0 && d.hi == 0.0), "{w}: {v:?}");
    }
}

#[test]
fn sched_sim_world_check_interval_holds_the_mean_and_fails_above_zero() {
    let d = [-3.0, -1.0, -2.0, -4.0, 0.5];
    let x = paired(&d, "w/p/j");
    assert!(x.lo <= x.mean && x.mean <= x.hi && x.lo >= -4.0 && x.hi <= 0.5, "{x:?}");
    assert_eq!(x, paired(&d, "w/p/j"), "the same key resamples the same way");
    let better = Verdict::of("w", "p", &[([1.0, 1.0, 0.0, 1.0], [2.0, 1.0, 0.0, 1.0]), ([1.0, 1.0, 0.0, 0.5], [3.0, 2.0, 0.0, 1.0])]);
    assert!(better.passes(), "{better:?}");
    let worse = Verdict::of("w", "p", &[([1.0, 1.0, 2.0, 1.0], [2.0, 2.0, 0.0, 1.0]), ([1.0, 1.0, 1.0, 1.0], [3.0, 3.0, 0.0, 1.0])]);
    assert_eq!(worse.fails(), vec!["lapse_f"]);
}
