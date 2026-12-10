//! The objective J worked out by hand on small extreme worlds, term by
//! term, under the steady weights: lambda 4, kappa0 1 point, beta 1,
//! eta 1, an attended refusal 2 points and every refusal kappa0, a
//! refusal's stall 0.25 h and a switch's 0.05 h.  Scenarios low /
//! level / high at 0.3 / 0.4 / 0.3; each pane's low band is set by hand,
//! the test panes' high band is the level times 1.5.  Amounts in weeks (0.01 is a point), speeds in weeks
//! an hour; every pane rewrites 0.001 at a switch.

use super::objective::{J, Params};
use super::tests::{acct, input, pane};
use super::*;

fn close(got: f64, want: f64, what: &str) {
    assert!((got - want).abs() < 1e-9, "{what}: {got} against {want}");
}

fn terms(j: &J, want: [f64; 7]) {
    for (got, (w, n)) in [j.a, j.b, j.c, j.d, j.e, j.f, j.g].into_iter().zip(want.into_iter().zip(["a", "b", "c", "d", "e", "f", "g"])) {
        close(got, w, n);
    }
    close(j.total, want.iter().sum(), "total");
}

fn priced(mut a: Account, price: [f64; 2]) -> Account {
    a.price = price;
    a
}

#[test]
fn sched_level2_objective_with_no_fable_demand() {
    // A1: week 0.5, window 0.2, renews past the horizon, prices (1, 0.5).
    // A2: week 0.3, window 0.1, renews at 12 h, prices (0.5, 0.25).
    // One plain pane on A2 at 0.01: low 0.004, high 0.015.
    // (a) at 12 h A2's week left is 0.3 - 12 x speed: low 0.252, level
    //     0.18, high 0.12; its window, which plain use does not touch,
    //     lapses whole, 0.1 in each.  0.3 x 0.352 + 0.4 x 0.28 + 0.3 x 0.22
    //     = 0.2836
    // (e) A1 is left 0.2 x 1 + 0.3 x 0.5 = 0.35.  A2 renews to 1 and
    //     0.5 and runs 12 h more: week 0.952 / 0.88 / 0.82, all of the
    //     window usable, 0.5 x 0.5 + (week - 0.5) x 0.25 = 0.363 /
    //     0.345 / 0.33.  -(0.3 x 0.713 + 0.4 x 0.695 + 0.3 x 0.68)
    //     = -0.6959
    // nobody waits, is refused or switches
    let a = [priced(acct(1, 0.5, 0.2, 100.0), [1.0, 0.5]), priced(acct(2, 0.3, 0.1, 12.0), [0.5, 0.25])];
    let mut p = [pane(10, 2, false, 0.0, 0.01)];
    p[0].low = [0.0, 0.004];
    let pl = evaluate(&input(&a, &p), &[Sched::STAY]);
    terms(&pl.j, [0.2836, 0.0, 0.0, 0.0, -0.6959, 0.0, 0.0]);
}

#[test]
fn sched_level2_objective_with_only_fable_demand() {
    // A1: week 0.4, window 0.1; A2: week 0.3, window spent; prices (1, 0.5),
    // neither renews.  One attended restricted pane on A1 at 0.005: low
    // 0.004, high 0.0075.
    // low: 0.096 used in the day, the window lasts, nothing else happens.
    // level: the window empties at 20 h; the pane is refused and no
    //     account serves its class, so it waits 4 h: 0.02 waited.
    // high: the window empties at 13.33 h, it waits 10.67 h: 0.08.
    // (b) 0.4 x 0.02 + 0.3 x 0.08 = 0.032
    // (c) a refusal: 4 x 0.001 + 0.25 x speed + 0.02 + 0.01: level 0.03525,
    //     high 0.035875; 0.4 x 0.03525 + 0.3 x 0.035875 = 0.0248625
    // (e) A2 is left 0.3 of plain only, 0.15.  A1 low: window 0.004 of a
    //     week 0.304, 0.004 + 0.3 x 0.5 = 0.154; level and high: week 0.3,
    //     window spent, 0.15.  -(0.3 x 0.304 + 0.4 x 0.3 + 0.3 x 0.3)
    //     = -0.3012; A1's other-model quota no demand can use costs nothing
    let a = [priced(acct(1, 0.4, 0.1, 100.0), [1.0, 0.5]), priced(acct(2, 0.3, 0.0, 100.0), [1.0, 0.5])];
    let mut p = [pane(10, 1, true, 0.005, 0.0)];
    p[0].attended = true;
    p[0].low = [0.004, 0.0];
    let pl = evaluate(&input(&a, &p), &[Sched::STAY]);
    terms(&pl.j, [0.0, 0.032, 0.0248625, 0.0, -0.3012, 0.0, 0.0]);
}

#[test]
fn sched_level2_objective_with_demand_far_below_supply() {
    // A1: week 0.9, window 0.4; A2: week 0.8, window 0.3; prices (1, 1),
    // neither renews.  A plain pane on A1 at 0.002 (low 0.0015), a
    // restricted one on A2 at 0.001 (low 0.0005).  The search keeps both
    // where they are.
    // (e) the weeks left after the day: low 0.864 + 0.788, level
    //     0.852 + 0.776, high 0.828 + 0.764.  -(0.3 x 1.652 + 0.4 x 1.628 +
    //     0.3 x 1.592) = -1.6244; every other term is nothing
    let a = [acct(1, 0.9, 0.4, 100.0), acct(2, 0.8, 0.3, 150.0)];
    let mut p = [pane(10, 1, false, 0.0, 0.002), pane(11, 2, true, 0.001, 0.0)];
    p[0].low = [0.0, 0.0015];
    p[1].low = [0.0005, 0.0];
    let pl = plan(&input(&a, &p), None);
    assert!(pl.switches.is_empty(), "{:?}", pl.switches);
    terms(&pl.j, [0.0, 0.0, 0.0, 0.0, -1.6244, 0.0, 0.0]);
}

#[test]
fn sched_level2_objective_with_demand_far_above_supply() {
    // A1: week 0.02, A2: week 0.03, no window, neither renews.  One
    // unattended plain pane on A1 at 0.01 (low 0.005), throwing away 0.002
    // of background work at a switch, planned onto A2 at once.
    // (f) 4 x (0.001 + 0.05 x 0.01 + 0.002) + 0.01 = 0.024
    // In every scenario A2 empties (low 6 h, level 3 h, high 2 h), the pane
    // is refused onto A1, A1 empties and it is refused again, onto nothing.
    // (c) two refusals of 4 x 0.001 + 0.25 x speed + 0.01: low 0.0305,
    //     level 0.033, high 0.0355; 0.3 x 0.0305 + 0.4 x 0.033 + 0.3 x
    //     0.0355 = 0.033
    // nothing is left, nothing lapses, nobody attended waits
    let a = [acct(1, 0.02, 0.0, 100.0), acct(2, 0.03, 0.0, 100.0)];
    let mut p = [pane(10, 1, false, 0.0, 0.01)];
    p[0].lost_work = 0.002;
    p[0].low = [0.0, 0.005];
    let i = input(&a, &p);
    let pl = evaluate(&i, &[Sched::one(1, 0)]);
    assert_eq!(pl.totals.refusals, 2);
    terms(&pl.j, [0.0, 0.0, 0.033, 0.0, 0.0, 0.024, 0.0]);
    assert_eq!(objective::of_scheds(&i, &[Sched::one(1, 0)]), pl.j);
    // balanced weighs the same switch at lambda 2 and kappa0 0.3 points:
    // 2 x 0.0035 + 0.003 = 0.01; its refusals 2 x 0.001 + 0.25 x speed
    // + 0.003 each: 0.3 x 0.0125 + 0.4 x 0.015 + 0.3 x 0.0175 = 0.015
    let b = Input { limits: Limits::BALANCED, ..i.clone() };
    assert_eq!(Params::of(b.limits.profile), Params::BALANCED);
    let pl = evaluate(&b, &[Sched::one(1, 0)]);
    terms(&pl.j, [0.0, 0.0, 0.015, 0.0, 0.0, 0.01, 0.0]);
}

#[test]
fn sched_level2_objective_with_one_account() {
    // A1: week 0.06, window 0.02, prices (1, 0.5), no renewal.  An attended
    // restricted pane at 0.002 (low 0.0005) and an unattended plain one at
    // 0.003 (low 0.0015).
    // low: 0.048 used, nobody refused; left window 0.008 of a week 0.012.
    // level: the window empties at 10 h (week 0.01 left), the restricted
    //     pane is refused and waits 14 h, 0.028; the plain one empties the
    //     week at 13.33 h and is refused onto nothing.
    // high (0.003, 0.0045): the window at 6.67 h (week 0.01), the
    //     restricted pane waits 17.33 h, 0.052; the plain one is refused
    //     at 8.89 h.
    // (b) 0.4 x 0.028 + 0.3 x 0.052 = 0.0268
    // (c) level 0.004 + 0.25 x 0.002 + 0.02 + 0.004 + 0.25 x 0.003 + 2 x
    //     0.01 = 0.04925, high 0.004 + 0.00075 + 0.02 + 0.004 + 0.001125 +
    //     0.02 = 0.049875; 0.4 x 0.04925 + 0.3 x 0.049875 = 0.0346625
    // (e) low 0.008 x 1 + 0.004 x 0.5 = 0.01; -(0.3 x 0.01) = -0.003
    let a = [priced(acct(1, 0.06, 0.02, 100.0), [1.0, 0.5])];
    let mut p = [pane(10, 1, true, 0.002, 0.0), pane(11, 1, false, 0.0, 0.003)];
    p[0].attended = true;
    p[0].low = [0.0005, 0.0];
    p[1].low = [0.0, 0.0015];
    let pl = evaluate(&input(&a, &p), &[Sched::STAY; 2]);
    assert!(pl.switches.is_empty());
    terms(&pl.j, [0.0, 0.0268, 0.0346625, 0.0, -0.003, 0.0, 0.0]);
}

#[test]
fn sched_level2_objective_with_a_window_renewal_alone_and_beta_two() {
    // A1: week 0.5, renews past the horizon; window 0.1, renews alone at
    // 6 h to 0.5; prices (1, 0.5).  One restricted pane on A1 at 0.005:
    // low 0.002, high 0.0075.
    // at 6 h the window lapses: low 0.088, level 0.07, high 0.055; the
    //     week is 0.488 / 0.47 / 0.455 and nothing of it lapses.
    // (a) 0.3 x 0.088 + 0.4 x 0.07 + 0.3 x 0.055 = 0.0709 at beta 1,
    //     0.1418 at beta 2
    // (e) 18 h more leave a week of 0.452 / 0.38 / 0.32 under a window
    //     larger than it, all usable by every class: -(0.3 x 0.452 +
    //     0.4 x 0.38 + 0.3 x 0.32) = -0.3836
    let mut a = [priced(acct(1, 0.5, 0.1, 100.0), [1.0, 0.5])];
    a[0].q.tf = 6.0;
    let mut p = [pane(10, 1, true, 0.005, 0.0)];
    p[0].low = [0.002, 0.0];
    let i = input(&a, &p);
    let pl = evaluate(&i, &[Sched::STAY]);
    terms(&pl.j, [0.0709, 0.0, 0.0, 0.0, -0.3836, 0.0, 0.0]);
    let r = objective::runs(&i, &[Sched::STAY]);
    let w = Params { beta: 2.0, ..Params::STEADY };
    terms(&J::of(&w, [&r[0], &r[1], &r[2]]), [0.1418, 0.0, 0.0, 0.0, -0.3836, 0.0, 0.0]);
}

#[test]
fn sched_level2_objective_measured_terms_are_only_what_was_measured() {
    use super::objective::Run;
    let w = Params::MEASURED;
    assert_eq!((w.lambda, w.kappa0, w.rho_att), (1.0, 0.0, 0.0));
    close(w.tau_ref_h, 67.0 / 3600.0, "refusal stall");
    // the notice's minute is the turn in flight, counted once in switch_lost
    close(w.tau_resume_h, 0.0, "no resume stall besides the turn in flight");
    let r = Run { refused_rw: 0.004, refused_speed: 0.02, refused_att_speed: 0.01, refused_n: 2, refused_att: 1, class_cost: 0.05, lapsed_w: 0.2, left_value: 0.1, ..Run::default() };
    let j = J::of(&w, [&r, &r, &r]);
    close(j.c, 0.004 + w.tau_ref_h * (0.02 + w.eta * 0.01), "c");
    let m = Run { switch_rw: 0.004, switch_speed: 0.06, switch_lost: 0.001, switches: 1, ..Run::default() };
    close(J::of(&w, [&m, &m, &m]).f, 0.004 + 0.001, "a switch: its rewrite and one turn in flight");
    // room at its shadow prices stands in for the lapse and what is left
    close(j.h, 0.05, "h");
    close(j.total, j.b + j.c + j.h, "total");
    // the charged weights are untouched
    let s = J::of(&Params::STEADY, [&r, &r, &r]);
    close(s.c, 4.0 * 0.004 + 0.25 * 0.02 + 0.02 + 0.02, "steady c");
    close(s.total, s.a + s.b + s.c + s.e, "steady total");
}
