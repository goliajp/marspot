use super::tests::{acct, input, pane};
use super::*;
use super::search::{Cost, better, tie};
use super::standing::{Standing, Verdict};

/// A restricted pane whose account's window runs out within the hour
/// (P1), a target whose week lapses at its renewal in 20 hours but whose
/// window lasts the pane only about 10 (P2), and one that lasts the whole
/// horizon (P3).  At money alone the move onto P2 wins, over staying and
/// over P3: it uses up week that would lapse there and is refused when
/// P2's window runs out, which costs no more than a rewrite.  The plan
/// does not move the pane onto P2.
#[test]
fn sched_level2_no_switch_onto_a_target_the_plan_itself_refuses_the_pane_on() {
    let a = [acct(1, 0.5, 0.008, 100.0), acct(2, 0.5, 0.1, 20.0), acct(3, 0.8, 0.4, 150.0)];
    let p = [pane(10, 1, true, 0.01, 0.0)];
    let i = input(&a, &p);
    let g = Grid::new(&i);
    let onto = |j: usize| evaluate(&i, &[Sched::one(j, g.first[0])]);
    let (idle, p2, p3) = (evaluate(&i, &[Sched::STAY]), onto(1), onto(2));
    assert_eq!(p2.totals.target_refusals, 1, "{:?}", p2.totals);
    assert_eq!(p3.totals.target_refusals, 0, "{:?}", p3.totals);
    assert!(p2.totals.money < p3.totals.money.min(idle.totals.money) - MIN_GAIN, "P2 {:?} P3 {:?} idle {:?}", p2.totals, p3.totals, idle.totals);
    let plan = plan(&i, None);
    assert!(plan.switches.iter().all(|s| s.to != 2), "{:?}", plan.switches);
    assert_eq!(plan.totals.target_refusals, 0);
}

/// Under protection the window running out on the panes moved onto an
/// account is not counted.
#[test]
fn sched_level2_target_refusals_are_counted_only_where_the_window_is_priced() {
    let a = [acct(1, 0.5, 0.008, 100.0), acct(2, 0.5, 0.1, 20.0), acct(3, 0.8, 0.4, 150.0)];
    let p = [pane(10, 1, true, 0.01, 0.0)];
    let mut i = input(&a, &p);
    i.limits = Limits::BALANCED;
    let g = Grid::new(&i);
    let p2 = evaluate(&i, &[Sched::one(1, g.first[0])]);
    assert!(p2.totals.refusals > 0, "{:?}", p2.totals);
    assert_eq!(p2.totals.target_refusals, 0, "{:?}", p2.totals);
}

/// Two restricted panes on P1, whose window runs out within the hour;
/// P2's window lasts one of them about 10 hours, P3's both for a while.
/// Moving one pane onto P3 refuses 4 panes over the horizon against 6
/// for doing nothing, one of them on P3: the plan takes it.
#[test]
fn sched_level2_a_plan_refusing_fewer_panes_in_all_is_taken_though_its_target_refuses_one() {
    let a = [acct(1, 0.5, 0.008, 100.0), acct(2, 0.5, 0.1, 150.0), acct(3, 0.8, 0.3, 150.0)];
    let p = [pane(10, 1, true, 0.01, 0.0), pane(11, 1, true, 0.01, 0.0)];
    let i = input(&a, &p);
    let idle = evaluate(&i, &[Sched::STAY, Sched::STAY]);
    let plan = plan(&i, None);
    assert!(!plan.switches.is_empty(), "idle {:?}", idle.totals);
    assert!(plan.totals.refusals < idle.totals.refusals, "plan {:?} idle {:?}", plan.totals, idle.totals);
    assert!(plan.totals.target_refusals > 0, "{:?}", plan.totals);
}

/// A plan's cost in a search whose idle plan refuses `idle` panes.
fn cost(money: f64, refusals: u16, target_refusals: u16, idle: u16) -> Cost {
    let totals = Totals { money, refusals, target_refusals, ..Totals::default() };
    Cost { money, eff: 0.0, totals, excess: totals.excess(idle) }
}

/// Target refusals rank first only beyond the refusals the plan averts
/// against doing nothing; within that, money ranks, and ties, as before.
#[test]
fn sched_level2_target_refusals_rank_first_only_beyond_the_refusals_averted() {
    // doing nothing refuses 5: one on a target among 1 in all is paid for
    assert!(better(&cost(1.0, 1, 1, 5), &cost(2.0, 5, 0, 5)));
    assert!(!better(&cost(2.0, 5, 0, 5), &cost(1.0, 1, 1, 5)));
    assert!(tie(&cost(1.0, 1, 1, 5), &cost(1.0, 5, 0, 5)));
    // as many refused as doing nothing: fewer on a target first, whatever the money
    assert!(better(&cost(2.0, 5, 0, 5), &cost(1.0, 5, 1, 5)));
    assert!(!tie(&cost(1.0, 5, 0, 5), &cost(1.0, 5, 1, 5)));
    // one refusal averted does not pay for two on a target
    assert!(better(&cost(3.0, 5, 0, 5), &cost(1.0, 4, 2, 5)));
}

/// Three plans on which ranking target refusals only between plans that
/// refuse as many panes went round in a circle: B before A (as many
/// refused, fewer on a target), A before C and C before B (by money).
/// Against the idle plan's 2 refusals C's target refusal is paid for and
/// A's is not: the order is C, B, A, and holds for every pair.
#[test]
fn sched_level2_the_ranking_with_target_refusals_is_transitive() {
    let (a, b, c) = (cost(1.0, 2, 1, 2), cost(3.0, 2, 0, 2), cost(2.0, 1, 1, 2));
    assert_eq!((a.excess, b.excess, c.excess), (1, 0, 0));
    assert!(better(&c, &b) && better(&b, &a) && better(&c, &a));
    let all = [a, b, c];
    for x in &all {
        assert!(!better(x, x));
        for y in &all {
            assert!(!(better(x, y) && better(y, x)));
            for z in &all {
                assert!(!(better(x, y) && better(y, z)) || better(x, z));
            }
        }
    }
}

/// A candidate that moves fewer panes onto a target refusing them
/// replaces the standing plan, at no lower money or efficiency.
#[test]
fn sched_level2_a_standing_switch_onto_a_target_that_refuses_the_pane_gives_way() {
    let a = [acct(1, 0.5, 0.008, 100.0), acct(2, 0.5, 0.1, 20.0), acct(3, 0.8, 0.4, 150.0)];
    let p = [pane(10, 1, true, 0.01, 0.0)];
    let i = input(&a, &p);
    let g = Grid::new(&i);
    let timed = evaluate(&i, &[Sched::one(1, g.first[0])]);
    let mut candidate = evaluate(&i, &[Sched::one(2, g.first[0])]);
    assert_eq!((timed.totals.target_refusals, candidate.totals.target_refusals), (1, 0));
    (candidate.totals.money, candidate.totals.eff) = (timed.totals.money, timed.totals.eff);
    let mut st = Standing::default();
    st.retime(&timed, 1000);
    let v = st.weigh(&candidate, Some(&timed), false, 1, 1000);
    assert!(matches!(v, Verdict::Adopted { changed: 1 }), "{v:?}");
    assert!(st.switches.iter().all(|s| s.to == 3), "{:?}", st.switches);
}
