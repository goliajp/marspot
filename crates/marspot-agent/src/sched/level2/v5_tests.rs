//! v5 on small stand-in fleets: the owner's five statements as
//! properties of the one model, and the acceptance cases T1 to T5.

use super::super::tests::{acct, input, pane};
use super::super::{Account, Pane};
use super::*;
use crate::quota::RHO0;

/// The stand-in panes' own bands (`tests::pane`), as the fleet's.
const SP: Spread = Spread { lo: [0.3, 0.6], hi: [1.5, 1.5], resets: [0.0; 2], fives: Fives::NONE };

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
    while let Some(x) = place(&i, &SP, &[], newcomer, |j| open[j]) {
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
    (1..=4).map(|sid| pane(sid, on, true, 0.01, 0.0)).collect()
}

#[test]
fn sched_v5_other_work_goes_where_the_week_holds_more_than_fable_can_use() {
    // statement 1: an other-model pane goes to the account below the split
    let a = split_fleet();
    let p = fable_load(1);
    let x = place(&input(&a, &p), &SP, &[], &plain_newcomer(0.002), |_| true).unwrap();
    assert_eq!(a[x.j].q.id, 2, "{x:?}");
    // on it the room Fable cannot use is free; past the split other work
    // takes room Fable needs
    let pr = prices(&input(&a, &p), &SP, &[]);
    assert_eq!(pr[1][1], 0.0, "{pr:?}");
    assert!(pr[0][1] > 0.0, "{pr:?}");
}

#[test]
fn sched_v5_fable_work_goes_where_the_week_is_past_the_split() {
    // statement 2: with other work filling the room below the split,
    // Fable work goes to the account past it
    let a = split_fleet();
    let p = vec![pane(9, 2, false, 0.0, 0.004)];
    let x = place(&input(&a, &p), &SP, &[], &fable_newcomer(0.004), |_| true).unwrap();
    assert_eq!(a[x.j].q.id, 1, "{x:?}");
    // and an other-model pane past the split is worth moving below it
    let mut p = fable_load(2);
    p.push(pane(9, 1, false, 0.0, 0.004));
    let i = input(&a, &p);
    let m = moves(&i, &SP, &[], |k| k == 4, |_, _| true);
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
    let x = place(&i, &SP, &[], &fable_newcomer(RHO0), |_| true).unwrap();
    assert_eq!(a[x.j].q.id, 2, "{x:?}");
    let helper = Pane { on: 2, ..fable_newcomer(RHO0) };
    assert!(moves(&i, &SP, &[helper], |_| true, |_, _| true).iter().all(|m| m.value <= 0.0));
}

#[test]
fn sched_v5_helpers_are_placed_by_the_same_model_and_counted_never_moved() {
    // statement 5 (T4): an other-model helper goes where other work's room
    // is, by the same J; a running helper counts in J and is never a move
    let a = [spent(), acct(2, 0.68, 0.5, 100.0)];
    let p = [pane(81, 2, true, RHO0, 0.0)];
    let i = input(&a, &p);
    let x = place(&i, &SP, &[], &plain_newcomer(RHO0), |_| true).unwrap();
    assert_eq!(a[x.j].q.id, 7, "{x:?}");
    let helper = Pane { on: 2, ..fable_newcomer(2.0 * RHO0) };
    let on = layout(&i);
    assert!(j(&i, &SP, &on, std::slice::from_ref(&helper)).total > j(&i, &SP, &on, &[]).total);
    let m = moves(&i, &SP, &[helper], |_| true, |_, _| true);
    assert!(m.iter().all(|m| m.sid != 901), "{m:?}");
}

#[test]
fn sched_v5_room_renewing_soon_is_used_first() {
    // T5: equal readings, one renews in two hours, the other in five days
    let a = [acct(1, 0.5, 0.25, 2.0), acct(2, 0.5, 0.25, 120.0)];
    let p: Vec<Pane> = (1..=3).map(|sid| pane(sid, 2, false, 0.0, 0.01)).collect();
    let i = input(&a, &p);
    assert_eq!(place(&i, &SP, &[], &plain_newcomer(0.01), |_| true).map(|x| x.j), Some(0));
    assert_eq!(place(&i, &SP, &[], &fable_newcomer(0.01), |_| true).map(|x| x.j), Some(0));
    let m = moves(&i, &SP, &[], |_| true, |_, _| true);
    assert_eq!(m.len(), 3, "{m:?}");
    assert!(m.iter().all(|m| m.to == 1 && m.value > 0.0), "{m:?}");
    // once the panes there use its room up before it renews, a newcomer
    // would only be refused there: the later room, which holds it, is
    // taken
    let a = [acct(1, 0.02, 0.01, 2.0), acct(2, 1.0, 0.5, 120.0)];
    let p: Vec<Pane> = (1..=3).map(|sid| pane(sid, 1, false, 0.0, 0.01)).collect();
    let x = place(&input(&a, &p), &SP, &[], &plain_newcomer(0.005), |_| true).unwrap();
    assert_eq!(x.j, 1, "{x:?}");
}

#[test]
fn sched_v5_two_accounts_alike_trade_no_panes() {
    let a = [acct(1, 0.5, 0.1, 100.0), acct(2, 0.5, 0.1, 100.0)];
    let p: Vec<Pane> = (1..=6).map(|sid| pane(sid, if sid <= 3 { 1 } else { 2 }, true, RHO0, 0.0)).collect();
    let m = moves(&input(&a, &p), &SP, &[], |_| true, |_, _| true);
    assert!(m.iter().all(|m| m.value <= 0.0), "{m:?}");
}

#[test]
fn sched_v5_a_closed_account_takes_nothing() {
    let mut shut = acct(1, 1.0, 0.5, 100.0);
    shut.q.open = false;
    let a = [shut, acct(2, 0.5, 0.25, 120.0)];
    let p = [pane(1, 2, false, 0.0, 0.01)];
    let i = input(&a, &p);
    assert_eq!(place(&i, &SP, &[], &plain_newcomer(0.01), |_| true).map(|x| x.j), Some(1));
    assert!(moves(&i, &SP, &[], |_| true, |_, _| true).is_empty());
    assert_eq!(prices(&i, &SP, &[])[0], [0.0, 0.0]);
}

#[test]
fn sched_v5_scenarios_read_the_fleets_day_band_not_a_panes() {
    // a pane whose own six-hour band is wide is planned at the fleet's day
    // band: its J is the same as a pane's with a narrow band
    let a = [acct(1, 0.3, 0.1, 100.0), acct(2, 0.5, 0.25, 120.0)];
    let narrow = [pane(1, 1, true, 4.0 * RHO0, 0.0)];
    let wide = [Pane { high: [narrow[0].speed[0] * 3.4, 0.0], ..narrow[0].clone() }];
    let (i, k) = (input(&a, &narrow), input(&a, &wide));
    assert_eq!(j(&i, &SP, &layout(&i), &[]), j(&k, &SP, &layout(&k), &[]));
    // the same layout runs short in the high Fable scenarios at a wide
    // fleet band and not at a narrow one
    let tight = Spread { lo: [0.8, 0.8], hi: [1.2, 1.2], ..SP };
    let loose = Spread { lo: [0.3, 0.6], hi: [3.4, 1.5], ..SP };
    let fleet: Vec<Pane> = (1..=6).map(|sid| pane(sid, 1, true, 2.0 * RHO0, 0.0)).collect();
    let f = input(&a, &fleet);
    assert!(j(&f, &loose, &layout(&f), &[]).unserved > j(&f, &tight, &layout(&f), &[]).unserved);
    assert_eq!(Spread::of(None), Spread { lo: [0.3, 0.6], hi: [2.5, 1.5], resets: [0.0; 2], fives: Fives::NONE });
    // a reset expected inside the day is room the short scenarios use
    let with = loose.clone().with_resets([1.0, 0.0]);
    assert!(j(&f, &with, &layout(&f), &[]).unserved < j(&f, &loose, &layout(&f), &[]).unserved);
}

#[test]
fn sched_v5_targets_alike_go_to_the_room_renewing_first() {
    // a pane leaving a spent account for two accounts that differ by the
    // minutes between their renewals goes to the one renewing first
    let a = [acct(1, 0.0, 0.0, 10.0), acct(2, 0.8, 0.4, 100.0), acct(3, 0.8, 0.4, 99.9)];
    let p = [pane(1, 1, false, 0.0, RHO0)];
    let m = moves(&input(&a, &p), &SP, &[], |_| true, |_, _| true);
    assert_eq!(m.len(), 1, "{m:?}");
    assert_eq!(m[0].to, 3, "{}", m[0].line());
}

#[test]
fn sched_v5_no_move_onto_room_that_turns_the_pane_away_within_the_day() {
    // account 2 holds two hours of the pane's Fable work, account 3 days of it
    let a = [acct(1, 0.0, 0.0, 10.0), acct(2, 0.8, 0.02, 100.0), acct(3, 0.8, 0.4, 120.0)];
    let p = [pane(1, 1, true, 0.01, 0.0)];
    let i = input(&a, &p);
    assert!(!holds(&i, &SP, &[2], &[], 0) && holds(&i, &SP, &[3], &[], 0));
    let m = moves(&i, &SP, &[], |_| true, |_, _| true);
    assert_eq!(m.iter().map(|m| m.to).collect::<Vec<_>>(), vec![3], "{m:?}");
    // the rule beside would move it off 3: nothing is left to propose
    assert!(moves(&i, &SP, &[], |_| true, |_, to| to != 3).is_empty());
}

#[path = "v5_t1_tests.rs"]
mod t1;

#[path = "v5_busy_tests.rs"]
mod busy;
