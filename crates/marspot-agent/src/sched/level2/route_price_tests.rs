use super::*;
use crate::sched::level2::{Account, Input, Limits, Sched, evaluate};
use crate::quota::{Class, RHO0};
use crate::sched::level1::snapshot_tests::{accounts, scenarios_now};
use crate::sched::level2::tests::{acct, input, pane};

fn newcomer(class: Class, share: f64) -> Newcomer {
    Newcomer { class, rate: RHO0, high: RHO0 * 1.5, life_h: H2, share: Some(share) }
}

/// The table at the readings of 2026-11-29 12:18, priced by level 1's
/// three scenarios there: the plan's panes leave P1 its 50 points of
/// each kind, P4 12.1 of its 23, and overrun P5 and P7.
fn snapshot(limits: Limits) -> Routing {
    let q = accounts();
    let a: Vec<Account> = q.iter().map(|x| Account { q: x.clone(), spare: x.n(), price: [1.0, 1.0] }).collect();
    let p = [pane(428, 7, true, 0.06, 0.04), pane(614, 5, true, 0.02, 0.0), pane(441, 4, false, 0.0, (0.23 - 0.121) / H2)];
    let i = Input { limits, ..input(&a, &p) };
    let s = scenarios_now();
    Routing::of(&i, &evaluate(&i, &[Sched::STAY; 3])).priced(&s.now_price, &s.price)
}

/// A pure-Fable newcomer goes to P1, the only account with Fable room the
/// plan leaves.  A newcomer whose main model is not Fable goes to P4 once
/// part of its use is Fable: on P1 that part draws the window, priced
/// 1.40 a point (Fable is short in the middle and high scenarios), on P4
/// it is served by other models at 0.70.  With no Fable use at all the
/// two price the same, 0.70, and P1 wins on room: P4's 12.1 points do not
/// last the newcomer's day, P1's 50 do.
#[test]
fn sched_route_snapshot_20261129_places_by_price() {
    for lim in [Limits::STEADY, Limits::BALANCED] {
        let r = snapshot(lim);
        assert_eq!(r.priced_pick(&newcomer(Class::Restricted, 1.0), None), Some(1));
        assert_eq!(r.priced_pick(&newcomer(Class::Plain, 0.3), None), Some(4), "{:?}", r.costs(&newcomer(Class::Plain, 0.3)));
        assert_eq!(r.priced_pick(&newcomer(Class::Plain, 0.0), None), Some(1), "{:?}", r.costs(&newcomer(Class::Plain, 0.0)));
    }
}

/// 2026-11-26 06:20, P6 spent: P3 has 50 points left, all Fable-usable,
/// P7 43 of other-model room only, P8 98 with about 47 of it; Fable is
/// short, so a window point is priced above a week point.  None of the
/// five Opus panes the refusal sends out goes to P3, with protection or
/// without it.
#[test]
fn sched_route_p3_scene_prices_fable_only_quota_above_other_model_room() {
    let mut a = [acct(6, 0.001, 0.0, 120.0), acct(3, 0.5, 0.5, 80.0), acct(7, 0.43, 0.0, 130.0), acct(8, 0.98, 0.51, 150.0)];
    a[1].spare = 0.05;
    let p = [pane(428, 3, true, 0.004, 0.0)];
    let price = vec![Some([1.4, 0.7]); 4];
    for lim in [Limits::STEADY, Limits::BALANCED, Limits::FULL] {
        let i = Input { limits: lim, ..input(&a, &p) };
        let mut r = Routing::of(&i, &evaluate(&i, &[Sched::STAY])).priced(&price, &price);
        let m = Newcomer { class: Class::Plain, rate: 0.003, high: 0.0045, life_h: H2, share: None };
        let went: Vec<u8> = (0..5).filter_map(|_| r.priced_pick(&m, Some(6)).and_then(|to| r.take(to, &m)).map(|x| x.to)).collect();
        assert_eq!(went.len(), 5, "{went:?}");
        assert!(went.iter().all(|to| *to == 7 || *to == 8), "{lim:?}: {went:?}");
    }
}

/// A refused pane is priced the same way, the account it leaves aside:
/// a Fable-sharing Opus pane refused on P4 at the snapshot goes to P1,
/// the only room left, and a refused pure-Fable pane too.
#[test]
fn sched_route_a_refused_pane_goes_where_it_costs_least() {
    let r = snapshot(Limits::STEADY);
    assert_eq!(r.priced_pick(&newcomer(Class::Plain, 0.3), Some(4)), Some(1));
    assert_eq!(r.priced_pick(&newcomer(Class::Restricted, 1.0), Some(7)), Some(1));
}
