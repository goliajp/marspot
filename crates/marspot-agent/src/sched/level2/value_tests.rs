//! A crowded Fable window replayed: six Fable panes and one plain pane
//! on an account with 40 points of week and 2.5 points of Fable room
//! left, renewing in two days.  Before the other accounts had Fable room
//! (one with its window spent, one refusing) no pane is valued.  Once
//! they have it, the six Fable panes are valued and the plain pane is
//! not; under every profile's weights the objective prefers waiting for
//! the refusal, which moves the herd as a switch would at about a
//! switch's price.  A lone attended Fable pane on the same account is
//! worth moving, and the executor's loop moves it once.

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

#[test]
fn sched_level2_value_no_pane_is_valued_before_the_others_had_fable_room() {
    let mut shut = acct(3, 1.0, 0.5, 100.0);
    shut.q.open = false;
    let a = [acct(2, 0.20, 0.0, 100.0), shut, crowded()];
    let p = fleet();
    assert!(flagged(&input(&a, &p)).is_empty());
}

#[test]
fn sched_level2_value_the_herd_is_valued_and_waiting_for_the_refusal_wins() {
    let a = roomy();
    for attended in [false, true] {
        for limits in [Limits::STEADY, Limits::BALANCED, Limits::FULL] {
            let mut p = fleet();
            p.iter_mut().for_each(|x| x.attended = attended);
            let i = Input { limits, ..input(&a, &p) };
            let all = best(&i, &flagged(&i));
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
fn sched_level2_value_a_lone_attended_fable_pane_is_moved_once() {
    let a = roomy();
    let mut p = vec![pane(81, 7, true, RHO0, 0.0)];
    p[0].attended = true;
    let mut moved = Vec::new();
    for _ in 0..3 {
        let i = input(&a, &p);
        let all = best(&i, &flagged(&i));
        all.iter().for_each(check);
        let Some(v) = all.iter().find(|v| v.value > 0.0) else { break };
        moved.push(v.to);
        p[0].on = v.to;
    }
    assert_eq!(moved.len(), 1, "{moved:?}");
}

#[test]
fn sched_level2_value_two_accounts_alike_are_not_valued() {
    let a = [acct(1, 0.5, 0.1, 100.0), acct(2, 0.5, 0.1, 100.0)];
    let p: Vec<_> = (1..=6).map(|sid| pane(sid, if sid <= 2 { 1 } else { 2 }, true, RHO0, 0.0)).collect();
    assert!(flagged(&input(&a, &p)).is_empty());
}

#[test]
fn sched_level2_value_a_window_renewing_before_it_runs_out_is_not_valued() {
    let mut soon = acct(7, 0.40, 0.025, 5.0);
    soon.q.tf = 0.5;
    let a = [acct(2, 0.70, 0.5, 100.0), soon];
    assert!(flagged(&input(&a, &fleet())).is_empty());
}
