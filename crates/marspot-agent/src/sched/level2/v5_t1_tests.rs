//! T1: the crowded Fable window with stand-in rounded readings.  Six
//! Fable panes and one other-model pane on an account with 40 points of
//! week and 2.5 of Fable room, renewing in two days; two accounts with
//! Fable room renewing in about four and five days; one nearly spent
//! with a little room only other models can use, renewing in a day and
//! a half.

use super::super::super::tests::{acct, input, pane};
use super::super::super::{Account, Pane};
use super::*;
use crate::quota::RHO0;

fn four() -> [Account; 4] {
    [acct(2, 0.68, 0.5, 105.0), acct(3, 1.0, 0.5, 89.0), acct(5, 0.09, 0.0, 38.0), acct(7, 0.40, 0.025, 48.0)]
}

fn fleet() -> Vec<Pane> {
    let mut p: Vec<Pane> = (81..=86).map(|sid| pane(sid, 7, true, RHO0, 0.0)).collect();
    p.push(pane(87, 7, false, 0.0, RHO0));
    p
}

/// Where the Fable panes end: the crowded account refuses them within
/// the hour (its 2.5 points at four points an hour), and each refused
/// pane is placed by `place` in turn, the ones placed before it counted
/// where they went.
fn ends(a: &[Account]) -> Vec<(u64, u8)> {
    let mut a = a.to_vec();
    let k = a.iter().position(|x| x.q.id == 7).unwrap();
    a[k].q.r -= a[k].q.f;
    a[k].q.f = 0.0;
    let mut placed: Vec<Pane> = vec![pane(87, 7, false, 0.0, RHO0)];
    let mut out = Vec::new();
    for sid in 81..=86 {
        let newcomer = pane(sid, 0, true, RHO0, 0.0);
        let x = place(&input(&a, &placed), &[], &newcomer, |_| true).unwrap();
        let to = a[x.j].q.id;
        out.push((sid, to));
        placed.push(Pane { on: to, ..newcomer });
    }
    out
}

#[test]
fn sched_v5_t1_fable_panes_end_on_fable_room_and_the_other_model_pane_stays() {
    let a = four();
    let p = fleet();
    let i = input(&a, &p);
    // the crowded account refuses every Fable pane within the hour in
    // every scenario: being refused there costs what a switch now does,
    // give or take the seconds between the notice and the stall
    let m = moves(&i, &[], |_| true);
    let other = m.iter().find(|m| m.sid == 87).unwrap();
    assert!(other.value <= 0.0, "{}", other.line());
    for m in m.iter().filter(|m| m.sid != 87) {
        assert!(matches!(m.to, 2 | 3), "{}", m.line());
    }
    let end = ends(&a);
    assert!(end.iter().all(|(_, to)| matches!(to, 2 | 3)), "{end:?}");
    // the room renewing first is used first: account 3 renews 16 hours
    // before account 2
    assert_eq!(end[0].1, 3, "{end:?}");
    // three on each: placed in turn, each where J rises least, and where
    // it rises alike, the dearer Fable room last and the room renewing
    // first first
    assert_eq!(end, [(81, 3), (82, 3), (83, 2), (84, 2), (85, 3), (86, 2)]);
    // within the day Fable room is used up in the high Fable scenarios
    // (weight 0.3) on every account with it, the room only other models
    // can use in none
    assert_eq!(prices(&i, &[]), [[0.3, 0.0], [0.3, 0.0], [0.0, 0.0], [0.3, 0.0]]);
    // a second other-model pane placed afresh: on the crowded account the
    // two would run out its 37.5 points at the high band within the day,
    // the account renewing in a day and a half holds 9; the room only
    // other models can use on account 3 (below the split) holds it
    let x = place(&i, &[], &pane(88, 0, false, 0.0, RHO0), |_| true).unwrap();
    assert_eq!(a[x.j].q.id, 3, "{x:?}");
}

#[test]
fn sched_v5_t1_three_accounts_renewing_together() {
    // the same window beside two accounts with Fable room renewing
    // together: the account with the least room only other models can
    // use takes the Fable panes first
    let a = [acct(2, 0.70, 0.5, 100.0), acct(3, 1.0, 0.5, 100.0), acct(7, 0.40, 0.025, 48.0)];
    let end = ends(&a);
    assert_eq!(end, [(81, 2), (82, 2), (83, 3), (84, 3), (85, 2), (86, 3)]);
}

