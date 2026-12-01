//! The room's shadow prices on small fleets whose answer is known.

use super::super::tests::{acct, input, pane};
use super::super::{Account, Pane};
use super::*;

fn renewing(id: u8, r: f64, f: f64, t: f64) -> Account {
    acct(id, r, f, t)
}

fn plain(n: u64, on: u8, rate: f64) -> Vec<Pane> {
    (0..n).map(|k| pane(100 + k, on, false, 0.0, rate)).collect()
}

#[test]
fn sched_level2_shadow_room_nobody_reaches_is_free_and_scarce_room_costs_a_point() {
    // nothing draws on the fleet: every point is free
    let a = [renewing(1, 0.5, 0.25, 100.0)];
    let p = prices(&input(&a, &[]));
    assert_eq!(p.at(0, 0.0), [0.0, 0.0]);
    // the week is used up before it renews: a point of it is a point
    let p = prices(&input(&a, &plain(1, 1, 0.01)));
    assert_eq!(p.at(0, 0.0), [1.0, 1.0], "{p:?}");
    // after the renewal the new week is more than the rest of the
    // horizon asks: free
    assert_eq!(p.at(0, 120.0), [0.0, 0.0], "{p:?}");
}

#[test]
fn sched_level2_shadow_room_renewing_soon_is_used_first() {
    // T5: equal readings, one renews in 2 hours, the other in 5 days;
    // the fleet uses more than both weeks hold before the later renewal
    let a = [renewing(1, 0.5, 0.25, 2.0), renewing(2, 0.5, 0.25, 120.0)];
    let p0 = plain(3, 2, 0.01);
    let i = input(&a, &p0);
    let p = prices(&i);
    assert_eq!(p.at(0, 0.0), [0.0, 0.0], "two hours cannot use it up: it lapses unused");
    assert_eq!(p.at(1, 0.0), [1.0, 1.0], "{p:?}");
    let open = [true, true];
    assert_eq!(place(&p, |j| open[j], false, 0.01, 1.0), Some(0));
    assert_eq!(place(&p, |j| open[j], true, 0.01, 1.0), Some(0));
    // once the soon one's room is what two hours use, it is as dear as
    // the other's and a newcomer goes where the most room is
    let a = [renewing(1, 0.02, 0.01, 2.0), renewing(2, 0.5, 0.25, 120.0)];
    let p = prices(&input(&a, &p0));
    assert_eq!(p.at(0, 0.0), [1.0, 1.0], "{p:?}");
    assert_eq!(place(&p, |j| open[j], false, 0.01, 1.0), Some(1));
}

#[test]
fn sched_level2_shadow_other_work_on_fable_room_costs_only_once_fable_needs_it() {
    // a stand-in account whose week holds more than its Fable window,
    // with Fable work heavy across the fleet: the week beyond the window
    // is free to other work, the window is dear
    let a = [renewing(2, 0.68, 0.5, 100.0), renewing(7, 0.40, 0.0, 48.0)];
    let mut p: Vec<Pane> = (81..=86).map(|sid| pane(sid, 2, true, 0.0067, 0.0)).collect();
    p.push(pane(87, 7, false, 0.0, 0.0067));
    let s = prices(&input(&a, &p));
    let [fable, other] = s.at(0, 0.0);
    assert_eq!(fable, 1.0, "{s:?}");
    assert_eq!(other, 0.0, "0.18 of the week only other work can use: {s:?}");
    // with the week no bigger than the window, other work eats Fable room
    let a = [renewing(2, 0.5, 0.5, 100.0), renewing(7, 0.40, 0.0, 48.0)];
    let s = prices(&input(&a, &p));
    assert_eq!(s.at(0, 0.0)[1], 1.0, "{s:?}");
}

#[test]
fn sched_level2_shadow_below_the_split_other_work_goes_where_fable_cannot_follow() {
    // T2: three accounts below half their week, Fable short fleet-wide;
    // other work fits in the room Fable cannot use, so it costs nothing
    // anywhere and goes where most of that room is: by week used less
    // half the Fable window used, smallest first
    let used = [(1, 0.10, 0.0), (2, 0.30, 0.2), (3, 0.45, 0.0)];
    let a: Vec<Account> = used.iter().map(|&(id, u, f)| renewing(id, 1.0 - u, 0.5 * (1.0 - f), 150.0)).collect();
    let mut p: Vec<Pane> = (1..=4).map(|sid| pane(sid, 3, true, 0.005, 0.0)).collect();
    p.push(pane(9, 3, false, 0.0, 0.002));
    let s = prices(&input(&a, &p));
    assert!(s.spans.iter().all(|x| x[0].plain == 0.0 && x[0].fable == 1.0), "{s:?}");
    let mut open = [true; 3];
    let mut order = Vec::new();
    while let Some(j) = place(&s, |j| open[j], false, 0.002, 1.0) {
        order.push(a[j].q.id);
        open[j] = false;
    }
    assert_eq!(order, [1, 2, 3]);
}

#[test]
fn sched_level2_shadow_fable_help_goes_where_fable_has_room() {
    // T3: an other-model pane on an account whose Fable window is spent
    // asks for Fable work: the helper goes where Fable has room
    let a = [renewing(7, 0.40, 0.0, 48.0), renewing(2, 0.68, 0.5, 100.0)];
    let p = [pane(87, 7, false, 0.0, 0.0067)];
    let s = prices(&input(&a, &p));
    assert_eq!(place(&s, |_| true, true, 0.0067, 2.0), Some(1));
    // T4: helpers of each class by the same prices: the other-model one
    // where the room Fable cannot use is
    assert_eq!(place(&s, |_| true, false, 0.0067, 2.0), Some(0));
}

#[test]
fn sched_level2_shadow_a_closed_account_holds_no_room() {
    // the same fleet with one account closed prices the other's room
    // as if the closed one were not there at all
    let mut shut = renewing(1, 1.0, 0.5, 100.0);
    shut.q.open = false;
    let p = plain(3, 2, 0.01);
    let with = prices(&input(&[shut, renewing(2, 0.5, 0.25, 120.0)], &p));
    let alone = prices(&input(&[renewing(2, 0.5, 0.25, 120.0)], &p));
    assert_eq!(with.served, alone.served, "{with:?}");
    assert_eq!(with.at(1, 0.0), alone.at(0, 0.0), "{with:?}");
    assert_eq!(with.at(1, 0.0), [1.0, 1.0], "{with:?}");
    assert!(with.spans[0].iter().all(|s| s.room == [0.0; 3]), "{with:?}");
    assert_eq!(place(&with, |_| true, false, 0.01, 1.0), Some(1));
}

#[test]
fn sched_level2_shadow_room_smaller_than_the_step_is_still_priced() {
    // a week left smaller than the step a price is read with: the step
    // shrinks to half the room, and the room still costs a point a point
    let a = [renewing(1, 4e-7, 0.0, 100.0)];
    let p = prices(&input(&a, &plain(1, 1, 0.01)));
    assert_eq!(p.at(0, 0.0)[1], 1.0, "{p:?}");
    // reading the prices leaves the fleet's room as it was
    assert_eq!(p, prices(&input(&a, &plain(1, 1, 0.01))));
}
