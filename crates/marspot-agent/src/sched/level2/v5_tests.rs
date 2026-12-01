//! v5 on small stand-in fleets: the owner's five statements as
//! properties of the one model, and the acceptance cases T1 to T5.

use super::super::tests::{acct, input, pane};
use super::super::{Account, Pane};
use super::*;
use crate::quota::RHO0;

fn plain_newcomer(rate: f64) -> Pane {
    pane(900, 0, false, 0.0, rate)
}

fn fable_newcomer(rate: f64) -> Pane {
    pane(901, 0, true, rate, 0.0)
}

/// The order `place` hands out accounts, each taken out once chosen.
fn order(a: &[Account], p: &[Pane], newcomer: &Pane) -> Vec<u8> {
    let i = input(a, p);
    let mut open = vec![true; a.len()];
    let mut out = Vec::new();
    while let Some(x) = place(&i, &[], newcomer, |j| open[j]) {
        out.push(a[x.j].q.id);
        open[x.j] = false;
    }
    out
}

/// Two accounts renewing together, Fable short fleet-wide: one past the
/// 50% split (its whole week is room Fable can use), one below it.
fn split_fleet() -> [Account; 2] {
    [acct(1, 0.30, 0.5, 150.0), acct(2, 0.80, 0.5, 150.0)]
}

fn fable_load(on: u8) -> Vec<Pane> {
    (1..=4).map(|sid| pane(sid, on, true, 0.005, 0.0)).collect()
}

#[test]
fn sched_v5_other_work_goes_where_the_week_holds_more_than_fable_can_use() {
    // statement 1: an other-model pane goes to the account below the split
    let a = split_fleet();
    let p = fable_load(1);
    let x = place(&input(&a, &p), &[], &plain_newcomer(0.002), |_| true).unwrap();
    assert_eq!(a[x.j].q.id, 2, "{x:?}");
    // on it the room Fable cannot use is free; past the split other work
    // takes room Fable needs
    let pr = prices(&input(&a, &p), &[]);
    assert_eq!(pr[1][1], 0.0, "{pr:?}");
    assert!(pr[0][1] > 0.0, "{pr:?}");
}

#[test]
fn sched_v5_fable_work_goes_where_the_week_is_past_the_split() {
    // statement 2: with other work filling the room below the split,
    // Fable work goes to the account past it
    let a = split_fleet();
    let p = vec![pane(9, 2, false, 0.0, 0.004)];
    let x = place(&input(&a, &p), &[], &fable_newcomer(0.004), |_| true).unwrap();
    assert_eq!(a[x.j].q.id, 1, "{x:?}");
    // and an other-model pane past the split is worth moving below it
    let mut p = fable_load(2);
    p.push(pane(9, 1, false, 0.0, 0.004));
    let i = input(&a, &p);
    let m = moves(&i, &[], |k| k == 4);
    assert!(m[0].to == 2 && m[0].value > 0.0, "{m:?}");
}

#[test]
fn sched_v5_below_the_split_accounts_are_taken_by_week_less_half_fable() {
    // statement 3 (T2): every account below the split, Fable short; other
    // work in order of the room Fable cannot use, 7d − Fable/2 smallest
    // first
    let used = [(3, 0.45, 0.0), (1, 0.10, 0.0), (2, 0.30, 0.2)];
    let a: Vec<Account> = used.iter().map(|&(id, u, f)| acct(id, 1.0 - u, 0.5 * (1.0 - f), 150.0)).collect();
    let mut p: Vec<Pane> = fable_load(3);
    p.push(pane(9, 3, false, 0.0, 0.002));
    assert_eq!(order(&a, &p, &plain_newcomer(0.002)), [1, 2, 3]);
}

/// A stand-in fleet like the crowded one of `value_tests`: an account
/// whose Fable room is nearly spent, with six Fable panes and an
/// other-model pane on it.
fn spent() -> Account {
    acct(7, 0.40, 0.0, 48.0)
}

#[test]
fn sched_v5_an_other_model_pane_asking_for_fable_gets_a_helper_where_fable_has_room() {
    // statement 4 (T3): the helper goes to an account with Fable room and
    // the pane stays where its own room is
    let a = [spent(), acct(2, 0.68, 0.5, 100.0)];
    let p = [pane(87, 7, false, 0.0, RHO0)];
    let i = input(&a, &p);
    let x = place(&i, &[], &fable_newcomer(RHO0), |_| true).unwrap();
    assert_eq!(a[x.j].q.id, 2, "{x:?}");
    let helper = Pane { on: 2, ..fable_newcomer(RHO0) };
    assert!(moves(&i, &[helper], |_| true).iter().all(|m| m.value <= 0.0));
}

#[test]
fn sched_v5_helpers_are_placed_by_the_same_model_and_counted_never_moved() {
    // statement 5 (T4): an other-model helper goes where other work's room
    // is, by the same J; a running helper counts in J and is never a move
    let a = [spent(), acct(2, 0.68, 0.5, 100.0)];
    let p = [pane(81, 2, true, RHO0, 0.0)];
    let i = input(&a, &p);
    let x = place(&i, &[], &plain_newcomer(RHO0), |_| true).unwrap();
    assert_eq!(a[x.j].q.id, 7, "{x:?}");
    let helper = Pane { on: 2, ..fable_newcomer(2.0 * RHO0) };
    let on = layout(&i);
    assert!(j(&i, &on, std::slice::from_ref(&helper)).total > j(&i, &on, &[]).total);
    let m = moves(&i, &[helper], |_| true);
    assert!(m.iter().all(|m| m.sid != 901), "{m:?}");
}

#[test]
fn sched_v5_room_renewing_soon_is_used_first() {
    // T5: equal readings, one renews in two hours, the other in five days
    let a = [acct(1, 0.5, 0.25, 2.0), acct(2, 0.5, 0.25, 120.0)];
    let p: Vec<Pane> = (1..=3).map(|sid| pane(sid, 2, false, 0.0, 0.01)).collect();
    let i = input(&a, &p);
    assert_eq!(place(&i, &[], &plain_newcomer(0.01), |_| true).map(|x| x.j), Some(0));
    assert_eq!(place(&i, &[], &fable_newcomer(0.01), |_| true).map(|x| x.j), Some(0));
    let m = moves(&i, &[], |_| true);
    assert_eq!(m.len(), 3, "{m:?}");
    assert!(m.iter().all(|m| m.to == 1 && m.value > 0.0), "{m:?}");
    // once the panes there use its room up before it renews, a newcomer
    // would only be refused there: the later room, which holds it, is
    // taken
    let a = [acct(1, 0.02, 0.01, 2.0), acct(2, 1.0, 0.5, 120.0)];
    let p: Vec<Pane> = (1..=3).map(|sid| pane(sid, 1, false, 0.0, 0.01)).collect();
    let x = place(&input(&a, &p), &[], &plain_newcomer(0.005), |_| true).unwrap();
    assert_eq!(x.j, 1, "{x:?}");
}

#[test]
fn sched_v5_two_accounts_alike_trade_no_panes() {
    let a = [acct(1, 0.5, 0.1, 100.0), acct(2, 0.5, 0.1, 100.0)];
    let p: Vec<Pane> = (1..=6).map(|sid| pane(sid, if sid <= 3 { 1 } else { 2 }, true, RHO0, 0.0)).collect();
    let m = moves(&input(&a, &p), &[], |_| true);
    assert!(m.iter().all(|m| m.value <= 0.0), "{m:?}");
}

#[test]
fn sched_v5_a_closed_account_takes_nothing() {
    let mut shut = acct(1, 1.0, 0.5, 100.0);
    shut.q.open = false;
    let a = [shut, acct(2, 0.5, 0.25, 120.0)];
    let p = [pane(1, 2, false, 0.0, 0.01)];
    let i = input(&a, &p);
    assert_eq!(place(&i, &[], &plain_newcomer(0.01), |_| true).map(|x| x.j), Some(1));
    assert!(moves(&i, &[], |_| true).is_empty());
    assert_eq!(prices(&i, &[])[0], [0.0, 0.0]);
}

#[path = "v5_t1_tests.rs"]
mod t1;
