//! A crowded Fable window replayed with stand-in rounded readings: six
//! Fable panes and one other-model pane on an account with 40 points of
//! week and 2.5 points of Fable room left, renewing in two days, beside
//! two accounts with Fable room.  The executor's loop is run pass by
//! pass under each way of valuing a move: one move a pass, a moved pane
//! is not moved again (the dwell), the day's cap holds.
//!
//! The layout wanted: the Fable panes on the accounts with Fable room,
//! the other-model pane where it is.

use super::super::tests::{acct, input, pane};
use super::super::{Limits, Pane};
use super::*;
use crate::quota::RHO0;

fn crowded() -> super::super::Account {
    acct(7, 0.40, 0.025, 48.0)
}

fn roomy() -> [super::super::Account; 3] {
    [acct(2, 0.70, 0.5, 100.0), acct(3, 1.0, 0.5, 100.0), crowded()]
}

fn fleet() -> Vec<Pane> {
    let mut panes: Vec<_> = (81..=86).map(|sid| pane(sid, 7, true, RHO0, 0.0)).collect();
    panes.push(pane(87, 7, false, 0.0, RHO0));
    panes
}

fn check(v: &Valued) {
    assert!((v.value - (v.before.total - v.after.total - v.switch)).abs() < 1e-12, "{}", v.line());
    assert!(v.switch > 0.0 && v.before.f == 0.0 && v.after.f == 0.0, "{}", v.line());
}

/// The executor's loop until nothing is worth moving: the moves made,
/// sid and target.
fn replay(a: &[super::super::Account], p: &mut [Pane], limits: Limits, costs: Costs) -> Vec<(u64, u8)> {
    let mut moved: Vec<(u64, u8)> = Vec::new();
    while moved.len() < limits.fleet_per_day {
        let i = Input { limits, ..input(a, p) };
        let all = best_by(&i, &flagged_by(&i, costs), costs);
        all.iter().for_each(check);
        let Some(v) = all.iter().find(|v| v.value > 0.0 && !moved.iter().any(|m| m.0 == v.sid)) else { break };
        moved.push((v.sid, v.to));
        p.iter_mut().filter(|x| x.sid == v.sid).for_each(|x| x.on = v.to);
    }
    moved
}

/// A stand-in fleet of four: two accounts with Fable room renewing in
/// about four and five days, one nearly spent with a little room only
/// other models can use renewing in a day and a half, and the crowded
/// one.
fn four() -> [super::super::Account; 4] {
    [acct(2, 0.68, 0.5, 105.0), acct(3, 1.0, 0.5, 89.0), acct(5, 0.09, 0.0, 38.0), crowded()]
}

#[test]
fn sched_level2_value_the_crowded_window_replayed_under_each_valuation() {
    let mut bad = Vec::new();
    for (world, a) in [("three", roomy().to_vec()), ("four", four().to_vec())] {
        for attended in [false, true] {
            for costs in Costs::ALL {
                let mut p = fleet();
                p.iter_mut().for_each(|x| x.attended = attended);
                let moves = replay(&a, &mut p, Limits::STEADY, costs);
                let left = p.iter().filter(|x| x.restricted && x.on == 7).count();
                // six Fable panes use up the Fable room of both roomy
                // accounts within the day: a pane moved now is refused
                // there later, so moving early saves only the refusal's
                // stall over the notice's; only J's charge for an attended
                // pane's refusal (two points) outweighs the measured switch
                let moving = attended && matches!(costs, Costs::Switch | Costs::Class);
                let class_right = left <= 1 && p.iter().filter(|x| x.restricted).all(|x| matches!(x.on, 2 | 3 | 7)) && matches!(p[6].on, 5 | 7);
                let ok = if moving { class_right && moves.len() == 6 } else { moves.is_empty() };
                if !ok {
                    bad.push(format!("{world} {attended} {}", costs.word()));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

#[test]
fn sched_level2_value_the_herd_is_valued_and_waiting_for_the_refusal_wins() {
    let a = roomy();
    for attended in [false, true] {
        for limits in [Limits::STEADY, Limits::BALANCED, Limits::FULL] {
            let mut p = fleet();
            p.iter_mut().for_each(|x| x.attended = attended);
            let i = Input { limits, ..input(&a, &p) };
            let all = best_by(&i, &flagged_by(&i, Costs::Charged), Costs::Charged);
            let sids: Vec<u64> = all.iter().map(|v| v.sid).collect();
            assert_eq!(sids, [81, 82, 83, 84, 85, 86], "the plain pane's room holds it");
            for v in &all {
                check(v);
                assert!(matches!(v.to, 2 | 3) && v.need == Need::Fable);
                assert!(v.value < 0.0, "{attended} {:?}: {}", limits.profile, v.line());
            }
        }
    }
}

#[test]
fn sched_level2_value_no_pane_is_valued_before_the_others_had_fable_room() {
    let mut shut = acct(3, 1.0, 0.5, 100.0);
    shut.q.open = false;
    let a = [acct(2, 0.20, 0.0, 100.0), shut, crowded()];
    let p = fleet();
    assert!(flagged_by(&input(&a, &p), Costs::Charged).is_empty());
    // measured, the Fable panes have nowhere to go and the other-model
    // pane gains nothing by moving
    let i = input(&a, &p);
    let all = best_by(&i, &flagged_by(&i, Costs::Measured), Costs::Measured);
    assert!(all.iter().all(|v| !v.need.eq(&Need::Fable) && v.value <= 0.0), "{all:?}");
}

#[test]
fn sched_level2_value_a_lone_attended_fable_pane_is_moved_once() {
    let a = roomy();
    for costs in Costs::ALL {
        let mut p = vec![pane(81, 7, true, RHO0, 0.0)];
        p[0].attended = true;
        let mut moved = Vec::new();
        for _ in 0..3 {
            let i = input(&a, &p);
            let all = best_by(&i, &flagged_by(&i, costs), costs);
            all.iter().for_each(check);
            let Some(v) = all.iter().find(|v| v.value > 0.0) else { break };
            moved.push(v.to);
            p[0].on = v.to;
        }
        assert_eq!(moved.len(), 1, "{} {moved:?}", costs.word());
    }
}

#[test]
fn sched_level2_value_two_accounts_alike_trade_no_panes() {
    let a = [acct(1, 0.5, 0.1, 100.0), acct(2, 0.5, 0.1, 100.0)];
    let mut p: Vec<_> = (1..=6).map(|sid| pane(sid, if sid <= 2 { 1 } else { 2 }, true, RHO0, 0.0)).collect();
    assert!(flagged_by(&input(&a, &p), Costs::Charged).is_empty());
    // measured, the fuller one hands a pane over until both hold three,
    // and then neither takes one back
    let mut moves = 0;
    for _ in 0..6 {
        let i = input(&a, &p);
        let all = best_by(&i, &flagged_by(&i, Costs::Measured), Costs::Measured);
        let Some(v) = all.iter().find(|v| v.value > 0.0).copied() else { break };
        p.iter_mut().filter(|x| x.sid == v.sid).for_each(|x| x.on = v.to);
        moves += 1;
    }
    assert_eq!(moves, 1);
    assert_eq!(p.iter().filter(|x| x.on == 1).count(), 3);
}

#[test]
fn sched_level2_value_a_window_renewing_before_it_runs_out_keeps_its_panes() {
    let mut soon = acct(7, 0.40, 0.025, 5.0);
    soon.q.tf = 0.5;
    let a = [acct(2, 0.70, 0.5, 100.0), soon];
    let p = fleet();
    let i = input(&a, &p);
    assert!(flagged_by(&i, Costs::Charged).is_empty());
    let all = best_by(&i, &flagged_by(&i, Costs::Measured), Costs::Measured);
    assert!(all.iter().all(|v| v.value <= 0.0), "{all:?}");
}

#[test]
fn sched_level2_value_a_pane_goes_to_room_that_renews_soon() {
    // T5 at pane level: equal readings, one account renews in 2 hours
    // and the fleet cannot use up its room by then: the other-model
    // panes on the account renewing in five days are worth moving there
    let a = [acct(1, 0.5, 0.25, 2.0), acct(2, 0.5, 0.25, 120.0)];
    let p: Vec<_> = (1..=3).map(|sid| pane(sid, 2, false, 0.0, 0.01)).collect();
    let i = input(&a, &p);
    let all = best_by(&i, &flagged_by(&i, Costs::Measured), Costs::Measured);
    assert_eq!(all.len(), 3, "{all:?}");
    assert!(all.iter().all(|v| v.to == 1 && v.value > 0.0), "{all:?}");
}

#[test]
fn sched_level2_value_measured_switch_is_its_rewrite_and_the_notice() {
    let a = roomy();
    let p = fleet();
    let i = input(&a, &p);
    // the notice's minute at the pane's speed, once: it is the turn in flight
    let want = p[0].rewrite + RHO0 / 60.0;
    assert!((p[0].lost_work - RHO0 / 60.0).abs() < 1e-15);
    assert!((switch_measured(&i, 0) - want).abs() < 1e-15);
    // J's own charge is four times the rewrite, the resume and the turn in flight, and a point
    let charged = 4.0 * (p[0].rewrite + 0.05 * RHO0 + p[0].lost_work) + 0.01;
    assert!(charged > 10.0 * want, "{charged} {want}");
    // no minute is charged besides lost_work
    let mut p = fleet();
    p[0].lost_work = 0.002;
    let i = input(&a, &p);
    assert!((switch_measured(&i, 0) - (p[0].rewrite + 0.002)).abs() < 1e-15);
}

/// 2026-12-12 11:25: P6 turned every model away with its week renewing in
/// 138 hours, and its Fable pane 479 was valued off it at 0.007-0.05,
/// below the switch of 0.0168, so it stayed where nothing answers it.
/// Staying gets nothing done until the renewal: leaving is worth at least
/// what P4, P11 or P12 carry of the pane and never less than the switch,
/// under every way of valuing it.  A five-hour window shutting the same
/// account for under `MUST_LAST_H` is valued as before.
#[test]
fn sched_level2_value_leaving_an_account_shut_for_days_is_worth_the_switch() {
    let shut = |five: Option<crate::quota::FiveHour>, r: f64| {
        let mut a = acct(6, r, 0.1, 138.0);
        a.q.open = false;
        a.q.five = five;
        a
    };
    let fleet = || {
        let mut p = vec![pane(479, 6, true, 0.021_559, 0.005_731)];
        p.extend([pane(611, 4, true, 0.004_451, 0.004_371), pane(437, 4, false, 0.0, 0.006_532), pane(488, 11, false, 0.0, 0.011_526), pane(614, 12, false, 0.0, 0.009_760)]);
        p
    };
    let others = [acct(4, 0.16, 0.175, 148.0), acct(11, 0.07, 0.225, 121.0), acct(12, 0.22, 0.25, 111.0)];
    let p = fleet();
    let week: Vec<_> = std::iter::once(shut(None, 0.0)).chain(others.iter().cloned()).collect();
    for costs in Costs::ALL {
        let i = input(&week, &p);
        let all = best_by(&i, &flagged_by(&i, costs), costs);
        let v = all.iter().find(|v| v.sid == 479).unwrap_or_else(|| panic!("{} {all:?}", costs.word()));
        assert!(matches!(v.to, 4 | 11 | 12) && v.value > 0.0, "{}: {}", costs.word(), v.line());
    }
    // a five-hour window renewing in two hours: the pane waits for it as before
    let five = Some(crate::quota::FiveHour { left: 0.0, renews_h: 2.0, full: crate::quota::FIVE_FULL });
    let soon: Vec<_> = std::iter::once(shut(five, 0.5)).chain(others.iter().cloned()).collect();
    // closed with half its week left and no five-hour window read: nothing
    // says for how long, so it is valued as before too
    let unexplained: Vec<_> = std::iter::once(shut(None, 0.5)).chain(others.iter().cloned()).collect();
    for (accounts, costs) in [&soon, &unexplained].into_iter().flat_map(|a| Costs::ALL.into_iter().map(move |c| (a, c))) {
        let i = input(accounts, &p);
        let all = best_by(&i, &flagged_by(&i, costs), costs);
        // the ways of valuing every pane value it, and only by J
        assert!(!costs.every_pane() || all.iter().any(|v| v.sid == 479), "{}: {all:?}", costs.word());
        all.iter().for_each(check);
    }
}
