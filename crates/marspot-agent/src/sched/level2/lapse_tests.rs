//! An account whose week renews within hours with most of it unused
//! takes the panes its five-hour windows can carry until then; a pane
//! that waits on a spent five-hour window costs the plan its work.

use super::ctx::Ctx;
use super::lapse_fill::carries;
use super::search::Eval;
use super::sim::Sim;
use super::sim_rules_tests::{account, input, pane, w};
use super::tally::Tally;
use super::{Account, Grid, Input, Pane, Plan, Sched, evaluate, exact, moves, plan};
use crate::quota::{FIVE_FULL, FIVE_H, FiveHour};

const FLEET: &str = include_str!("../../../tests/fixtures/sched_lapse_20261210_07z.tsv");

fn fleet() -> (Vec<Account>, Vec<Pane>) {
    let (mut accounts, mut panes) = (Vec::new(), Vec::new());
    for line in FLEET.lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = line.split('\t').collect();
        let n = |k: usize| f[k].parse::<f64>().expect("a number");
        match f[0] {
            "account" => {
                let mut a = account(f[1].parse().expect("an id"), n(2), n(3), n(4), w(n(5)));
                if f[6] != "-" {
                    a.q.five = Some(FiveHour { left: (1.0 - n(6)) * FIVE_FULL, renews_h: n(7), full: FIVE_FULL });
                }
                accounts.push(a);
            }
            "pane" => panes.push(pane(f[1].parse().expect("a sid"), f[2].parse().expect("an id"), n(3), n(4))),
            _ => panic!("{line}"),
        }
    }
    (accounts, panes)
}

/// P11's and P5's indices in the fixture.
const P11: usize = 10;
const P5: usize = 4;

/// A pane left on P5 that P11's windows would still carry, joining it
/// at some cut before its renewal.
fn room_for(i: &Input, g: &Grid, scheds: &[Sched]) -> Option<u64> {
    let r = g.renews[P11].expect("P11 renews inside the horizon");
    (0..i.panes.len()).filter(|&k| g.on[k] == Some(P5) && scheds[k] == Sched::STAY && g.target(i, k, P11)).find_map(|k| {
        (g.first[k]..r).any(|c| {
            let mut with = scheds.to_vec();
            with[k] = Sched::one(P11, c);
            carries(i, g, &with, P11)
        })
        .then_some(i.panes[k].sid)
    })
}

fn onto_p11(p: &Plan) -> Vec<u64> {
    p.switches.iter().filter(|s| s.to == 11 && s.order == 0).map(|s| s.sid).collect()
}

/// P11 renews in five hours with 70 % of its week unused while its
/// five-hour windows carry about 50 points until then: the plan moves
/// panes off P5 until no pane left there fits P11's windows, and fills
/// no window past what it holds.  The live plan of that morning moved
/// four, which leaves room for more.
#[test]
fn sched_level2_an_account_lapsing_soon_takes_every_pane_its_five_hour_windows_carry() {
    let (a, p) = fleet();
    let i = input(&a, &p);
    let g = Grid::new(&i);
    let pl = plan(&i, None);
    let moved = onto_p11(&pl);
    assert!(carries(&i, &g, &pl.scheds, P11), "P11 filled past its five-hour windows: {:?}", pl.switches);
    assert_eq!(room_for(&i, &g, &pl.scheds), None, "P11 still carries more; moved {moved:?}: {:?}", pl.switches);
    assert!(moved.len() > 4, "{moved:?}");
    // the four fastest panes on P5 moved at once, as the live plan did
    let mut fastest: Vec<usize> = (0..p.len()).filter(|&k| g.on[k] == Some(P5)).collect();
    marspot_sort::by(&mut fastest, |x, y| (p[*y].speed[0] + p[*y].speed[1]).total_cmp(&(p[*x].speed[0] + p[*x].speed[1])));
    let mut four = vec![Sched::STAY; p.len()];
    for &k in &fastest[..4] {
        four[k] = Sched::one(P11, g.first[k]);
    }
    assert!(carries(&i, &g, &four, P11));
    assert!(room_for(&i, &g, &four).is_some(), "four panes moved leave P11 room for none");
}

/// A pane waiting on a spent five-hour window costs the work it does
/// not do, less what the week it did not use is worth at the end (half a
/// point a point here).
#[test]
fn sched_level2_a_pane_waiting_on_its_five_hour_window_costs_its_work() {
    let mut a = vec![account(1, 0.5, 0.0, 100.0, 0.5)];
    a[0].price = [0.5, 0.5];
    a[0].q.five = Some(FiveHour { left: 0.0, renews_h: 1.0, full: FIVE_FULL });
    let p = vec![pane(1, 1, 0.5, 0.5)];
    let t = evaluate(&input(&a, &p), &[Sched::STAY]).totals;
    let rate = p[0].speed[0] + p[0].speed[1];
    let mut none = a.clone();
    none[0].q.five = None;
    let free = evaluate(&input(&none, &p), &[Sched::STAY]).totals;
    assert!(t.money >= free.money + 0.5 * rate - 1e-9, "{t:?} {free:?}");
}

/// A window read as spent with its renewal more than five hours off is
/// full again within five hours, as the run has it: a pane joining the
/// account after that is carried, one joining now is not.
#[test]
fn sched_level2_a_window_read_renewing_past_five_hours_is_carried_from_five() {
    let mut a = vec![account(1, 0.5, 0.0, 100.0, 0.5), account(2, 0.3, 0.0, 9.0, w(30.0))];
    a[1].q.five = Some(FiveHour { left: 0.0, renews_h: 8.0, full: FIVE_FULL });
    let p = vec![pane(1, 1, 0.0, 1.0)];
    let i = input(&a, &p);
    let g = Grid::new(&i);
    let r = g.renews[1].expect("the week renews inside the horizon");
    let after = (0..r).find(|&c| g.cuts[c] >= FIVE_H - 1e-9).expect("a cut between five hours and the week's renewal");
    assert!(carries(&i, &g, &[Sched::one(1, after)], 1), "cuts {:?}", g.cuts);
    assert!(!carries(&i, &g, &[Sched::one(1, 0)], 1));
}

/// Account index 1 renews its week in four hours with `week` points
/// left, its five-hour window, renewing after that, with `left`; account
/// index 0 is `other`.
fn lapsing(other: Account, week: f64, left: f64) -> Vec<Account> {
    let mut a = vec![other, account(2, 1.0 - w(week), 1.0, 4.0, w(20.0))];
    a[1].q.five = Some(FiveHour { left: w(left), renews_h: 4.5, full: FIVE_FULL });
    a
}

fn eval<'a, 'b>(i: &'a Input<'b>, g: &'a Grid) -> Eval<'a, 'b> {
    let ctx = Ctx::new(i, g);
    let sim = Sim::new(&ctx);
    let mut e = Eval { ctx, sim, charge: 0.0, tally: Tally::default(), idle_refusals: 0 };
    e.idle_refusals = e.cost(&vec![Sched::STAY; i.panes.len()]).totals.refusals;
    e
}

/// Panes whose schedule takes them to account index 1 first.
fn onto_l(s: &[Sched]) -> usize {
    s.iter().filter(|x| x.hops().first().is_some_and(|h| h.to == 1)).count()
}

/// Exact mode: two panes at a point an hour, four hours to the renewal.
/// A window of 9 points carries both and the pass moves both; one of 6
/// carries one, and the pass moves one, not both.
#[test]
fn sched_level2_exact_mode_fills_a_lapsing_account_only_as_far_as_its_window_carries() {
    let p = vec![pane(1, 1, 0.0, 1.0), pane(2, 1, 0.0, 1.0)];
    for (left, want) in [(9.0, 2), (6.0, 1)] {
        let a = lapsing(account(1, 0.5, 0.0, 100.0, w(50.0)), 20.0, left);
        let i = input(&a, &p);
        let g = Grid::new(&i);
        let found = exact::run(&mut eval(&i, &g), &[Sched::STAY; 2], &[0, 1]).expect("exact mode applies");
        assert!(carries(&i, &g, &found, 1), "window {left}: {found:?}");
        assert_eq!(onto_l(&found), want, "window {left}: {found:?}");
    }
}

/// A pair swap: a pane at a point an hour cannot go to the lapsing
/// account alone (with the two panes there, at half a point and a tenth,
/// it would not last three hours at the high band), only in exchange for
/// the faster of them.  A window of 5 points carries the pane and the
/// slow one to the renewal and the swap is kept; one of 3 carries only
/// the two there now, and it is not.
#[test]
fn sched_level2_a_pair_swap_onto_a_lapsing_account_holds_to_its_window() {
    let p = vec![pane(1, 1, 0.0, 1.0), pane(2, 2, 0.0, 0.5), pane(3, 2, 0.0, 0.1)];
    for (left, swapped) in [(5.0, true), (3.0, false)] {
        let a = lapsing(account(1, 0.0, 1.0, 100.0, w(50.0)), 10.0, left);
        let i = input(&a, &p);
        let g = Grid::new(&i);
        assert!(!g.target(&i, 0, 1), "the pane may go alone");
        let mut e = eval(&i, &g);
        let mut cur = vec![Sched::STAY; 3];
        let mut cost = e.cost(&cur);
        moves::pairs_and_chains(&mut e, &mut cur, &mut cost, &[0, 1]);
        assert!(carries(&i, &g, &cur, 1), "window {left}: {cur:?}");
        assert_eq!(cur[0].hops().first().map(|h| h.to), swapped.then_some(1), "window {left}: {cur:?}");
    }
}
