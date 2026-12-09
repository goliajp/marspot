use super::*;
use crate::sched::level2::tests::{acct, input, pane};
use crate::sched::level2::{Account, Sched, evaluate, plan};

fn helper(class: Class) -> Newcomer {
    let rate = crate::quota::RHO0;
    Newcomer { class, rate, high: rate * 1.5, life_h: 0.25, share: None }
}

fn long(class: Class, rate: f64) -> Newcomer {
    Newcomer { class, rate, high: rate * 1.5, life_h: H2, share: None }
}

#[test]
fn sched_route_plain_capacity_first_then_the_renewal_inside_the_day_then_the_longest() {
    // P1 has no week beyond its Fable window; P2 renews in 10 h; P3 and P4 do not
    // renew inside the day, P4 has more room for the same load
    let mut a = [acct(1, 0.3, 0.3, 30.0), acct(2, 0.2, 0.0, 10.0), acct(3, 0.3, 0.0, 100.0), acct(4, 0.6, 0.0, 120.0)];
    // level 1 leaves the plain class some of P1 beyond the reserve
    a[0].spare = 0.1;
    let p = [pane(10, 3, false, 0.0, 0.004), pane(11, 4, false, 0.0, 0.004)];
    let i = input(&a, &p);
    let r = Routing::of(&i, &plan(&i, None));
    assert_eq!(r.order(Class::Plain), vec![2, 4, 3, 1]);
}

#[test]
fn sched_route_a_fable_helper_goes_to_the_fable_capacity_that_renews_first() {
    // P3's Fable window renews in 9 h with room on it; P5 renews in 4 days
    let a = [acct(5, 0.9, 0.4, 96.0), acct(3, 0.1, 0.06, 9.0), acct(7, 0.5, 0.0, 40.0)];
    let p = [pane(10, 5, true, 0.004, 0.0)];
    let i = input(&a, &p);
    let mut r = Routing::of(&i, &plan(&i, None));
    assert_eq!(r.order(Class::Restricted), vec![3, 5]);
    assert_eq!(r.place(&helper(Class::Restricted), None).map(|x| x.to), Some(3));
}

#[test]
fn sched_route_a_batch_of_ten_helpers_spreads_over_the_entries() {
    // each helper is expected to use 0.67 points an hour for 15 minutes;
    // P2 holds about three of them, P4 the rest; P2 reads 98%, of which
    // level 1 leaves the plain class half a point (a reading of 99% or
    // 100% is no entry while P4 has room)
    let mut a = [acct(2, 0.02, 0.0, 10.0), acct(4, 0.6, 0.0, 120.0)];
    a[0].spare = 0.005;
    let i = input(&a, &[]);
    let mut r = Routing::of(&i, &plan(&i, None));
    let to: Vec<u8> = (0..10).map(|_| r.place(&helper(Class::Plain), None).expect("an entry").to).collect();
    let on2 = to.iter().filter(|t| **t == 2).count();
    assert!((2..=3).contains(&on2), "{to:?}");
    assert!(to[..on2].iter().all(|t| *t == 2) && to[on2..].iter().all(|t| *t == 4), "the first entry first, then the next: {to:?}");
}

#[test]
fn sched_route_the_plan_s_switches_take_room_on_their_target() {
    // the plan holds pane 10's switch off P1, which empties, onto P2
    let a = [acct(1, 0.02, 0.0, 100.0), acct(2, 0.2, 0.0, 120.0), acct(3, 0.2, 0.0, 110.0)];
    let p = [pane(10, 1, false, 0.0, 0.006), pane(11, 1, false, 0.0, 0.002), pane(12, 1, false, 0.0, 0.004)];
    let i = input(&a, &p);
    let pl = plan(&i, None);
    let moved: Vec<u8> = pl.switches.iter().map(|s| s.to).collect();
    assert!(!moved.is_empty());
    let with = Routing::of(&i, &pl);
    let stay = Routing::of(&i, &evaluate(&i, &[Sched::STAY; 3]));
    for to in moved {
        let room = |r: &Routing| r.rooms.iter().find(|x| x.id == to).map(|x| x.left(Class::Plain)).unwrap();
        assert!(room(&with) < room(&stay) - 0.01, "P{to}: {} against {}", room(&with), room(&stay));
    }
}

#[test]
fn sched_route_a_long_newcomer_skips_an_account_that_does_not_last_it_six_hours() {
    // P2 holds 1 point, renews in 30 h: a short helper fits, a pane at 0.6
    // points an hour does not last six hours there
    let a = [acct(2, 0.01, 0.0, 30.0), acct(4, 0.3, 0.0, 120.0)];
    let i = input(&a, &[]);
    let r = Routing::of(&i, &plan(&i, None));
    assert_eq!(r.clone().place(&helper(Class::Plain), None).map(|x| x.to), Some(4), "P4 lasts longest");
    let mut short = r.clone();
    short.rooms.retain(|x| x.id == 2);
    assert_eq!(short.clone().place(&helper(Class::Plain), None).map(|x| x.to), Some(2));
    let p = short.place(&long(Class::Plain, 0.006), None).expect("the only account, short");
    assert!(p.to == 2 && p.short, "{p:?}");
}

#[test]
fn sched_route_closed_and_stale_accounts_are_not_entries() {
    let mut a = [acct(1, 0.5, 0.2, 50.0), acct(2, 0.5, 0.2, 60.0), acct(3, 0.5, 0.2, 70.0)];
    a[0].q.open = false;
    a[1].q.stale = true;
    let i = input(&a, &[]);
    let r = Routing::of(&i, &plan(&i, None));
    assert_eq!(r.order(Class::Plain), vec![3]);
    assert_eq!(r.order(Class::Restricted), vec![3]);
}

#[test]
fn sched_route_an_open_agent_goes_where_the_most_is_left() {
    let a = [acct(1, 0.05, 0.0, 100.0)];
    let i = input(&a, &[]);
    let r = Routing::of(&i, &plan(&i, None));
    let m = helper(Class::Plain);
    assert_eq!(r.clone().with_others(&[("b", 0.16), ("c", 0.02)]).agent_for(&m), Some("b"));
    assert_eq!(r.clone().with_others(&[("b", 0.0)]).agent_for(&m), None);
    assert_eq!(r.with_others(&[]).agent_for(&m), None);
}

#[test]
fn sched_route_another_agent_must_hold_the_newcomer_for_its_lifetime() {
    // the planned agent has nothing left; agent b has 2 points: a
    // quarter-hour helper fits, a pane at 0.6 points an hour that lives
    // the day does not
    let a = [acct(1, 0.0, 0.0, 100.0)];
    let i = input(&a, &[]);
    let r = Routing::of(&i, &plan(&i, None)).with_others(&[("b", 0.02)]);
    assert_eq!(r.agent_for(&helper(Class::Plain)), Some("b"));
    assert_eq!(r.agent_for(&long(Class::Plain, 0.006)), None, "two points do not hold a pane that uses 14.4 over the day");
    let big = r.with_others(&[("b", 0.02), ("c", 0.2)]);
    assert_eq!(big.agent_for(&long(Class::Plain, 0.006)), Some("c"));
}

#[test]
fn sched_route_line_lists_each_class_in_order_with_its_room() {
    let a = [acct(2, 0.2, 0.0, 10.0), acct(4, 0.6, 0.1, 120.0)];
    let i = input(&a, &[]);
    let r = Routing::of(&i, &plan(&i, None)).with_others(&[("b", 0.16)]);
    assert_eq!(r.line(), "fable=P4=10.0 plain=P2=20.0,P4=50.0 others=b=16.0");
}

#[test]
fn sched_route_a_moving_pane_is_not_placed_on_the_account_it_leaves() {
    let a = [acct(2, 0.2, 0.0, 10.0), acct(4, 0.6, 0.0, 120.0)];
    let i = input(&a, &[]);
    let mut r = Routing::of(&i, &plan(&i, None));
    let m = Newcomer { class: Class::Plain, rate: 0.004, high: 0.006, life_h: H2, share: None };
    assert_eq!(r.clone().place(&m, None).map(|x| x.to), Some(2), "P2 renews inside the day");
    let q = r.place(&m, Some(2)).expect("P4 holds it");
    assert_eq!(q.to, 4);
    assert!((q.before - q.after - 0.004 * H2).abs() < 1e-9, "{q:?}");
}

/// P6 spent: P3 has 50 points left, all Fable-usable,
/// P7 43 points of other-model room only, P8 98 with about 47 of it.
/// Under balanced, with Fable short, the five Opus panes the refusal
/// sends out go to P7 and P8 and none to P3; under steady P3 is last.
#[test]
fn sched_route_p3_scenario_sends_no_opus_pane_to_fable_only_quota() {
    let mut a = [acct(6, 0.001, 0.0, 120.0), acct(3, 0.5, 0.5, 80.0), acct(7, 0.43, 0.0, 130.0), acct(8, 0.98, 0.51, 150.0)];
    // level 1 lends the plain class a little of P3's reserve
    a[1].spare = 0.05;
    let p = [pane(428, 3, true, 0.004, 0.0)];
    let mut i = input(&a, &p);
    i.limits = crate::sched::level2::Limits::BALANCED;
    let mut r = Routing::of(&i, &plan(&i, None));
    assert!(!r.order(Class::Plain).contains(&3), "{:?}", r.order(Class::Plain));
    let went: Vec<u8> = (0..5).filter_map(|_| r.place(&long(Class::Plain, 0.003), Some(6)).map(|x| x.to)).collect();
    assert_eq!(went.len(), 5, "{went:?}");
    assert!(went.iter().all(|to| *to == 7 || *to == 8), "{went:?}");
    i.limits = crate::sched::level2::Limits::STEADY;
    let s = Routing::of(&i, &plan(&i, None));
    assert_eq!(s.order(Class::Plain).last(), Some(&3));
}

#[test]
fn sched_route_under_protection_a_refused_unattended_pane_keeps_off_an_attended_pane_s_account() {
    // pane 10 is refused on P1; P2 has an attended pane and lasts longest,
    // P3 holds pane 12 nobody is at; pane 11 is attended, pane 10 is not
    let a = [acct(1, 0.01, 0.0, 100.0), acct(2, 0.6, 0.0, 120.0), acct(3, 0.3, 0.0, 110.0)];
    let mut p = [pane(10, 1, false, 0.0, 0.004), pane(11, 2, false, 0.0, 0.004), pane(12, 3, false, 0.0, 0.004)];
    p[1].attended = true;
    let m = long(Class::Plain, 0.004);
    let mut i = input(&a, &p);
    i.limits = crate::sched::level2::Limits::BALANCED;
    let pl = plan(&i, None);
    let to = |r: RefusedTo| if let RefusedTo::To(x) = r { Some(x.to) } else { None };
    assert_eq!(to(Routing::of(&i, &pl).place_refused(&m, 1, 10, None)), Some(3), "not onto the attended pane's account");
    // the attended pane itself, and an unknown pane, take the best account
    assert_eq!(to(Routing::of(&i, &pl).place_refused(&m, 3, 11, None)), Some(2));
    assert_eq!(to(Routing::of(&i, &pl).place_refused(&m, 1, 99, None)), Some(2));
    // with P3 gone, the refused unattended pane takes P2 rather than stay
    // where nothing answers it
    let b = [a[0].clone(), a[1].clone(), acct(3, 0.0, 0.0, 110.0)];
    let i2 = Input { accounts: &b, ..i };
    assert_eq!(to(Routing::of(&i2, &plan(&i2, None)).place_refused(&m, 1, 10, None)), Some(2), "a refused pane never waits");
    // steady prices Fable and keeps nothing back
    let steady = Input { limits: crate::sched::level2::Limits::STEADY, ..i2 };
    assert_eq!(to(Routing::of(&steady, &plan(&steady, None)).place_refused(&m, 1, 10, None)), Some(2));
}

/// A Fable pane nobody is at, refused on an account whose Fable is gone,
/// goes to the only account with Fable left although an attended pane is
/// on it: it can do nothing where it is.
#[test]
fn sched_route_a_refused_unattended_fable_pane_takes_an_attended_pane_s_account() {
    let a = [acct(1, 0.36, 0.0, 100.0), acct(2, 0.49, 0.3, 120.0)];
    let mut p = [pane(10, 1, true, 0.004, 0.0), pane(11, 2, true, 0.004, 0.0)];
    p[1].attended = true;
    let mut i = input(&a, &p);
    i.limits = crate::sched::level2::Limits::BALANCED;
    let m = long(Class::Restricted, 0.004);
    let got = Routing::of(&i, &plan(&i, None)).place_refused(&m, 1, 10, Some(2));
    assert!(matches!(got, RefusedTo::To(x) if x.to == 2), "{got:?}");
}

/// Twenty-four hours of the plan's panes need more than each account
/// holds: every room is below zero.  A newcomer still goes somewhere:
/// to today's rule's account when it may go there, else where the most
/// room is left after its use, and a batch spreads.
#[test]
fn sched_route_a_short_fleet_places_the_newcomer_where_it_costs_least() {
    let a = [acct(1, 0.3, 0.0, 100.0), acct(2, 0.2, 0.0, 100.0), acct(3, 0.1, 0.0, 100.0)];
    let p = [pane(10, 1, false, 0.0, 0.02), pane(11, 2, false, 0.0, 0.01), pane(12, 3, false, 0.0, 0.006)];
    let i = input(&a, &p);
    let mut r = Routing::of(&i, &evaluate(&i, &[Sched::STAY; 3]));
    assert!(r.order(Class::Plain).is_empty(), "no entry has room");
    // the most room left first
    assert_eq!(r.line(), "fable=- plain=P2=-4.0,P3=-4.4,P1=-18.0 others=-");
    assert_eq!(r.clone().place_or(&helper(Class::Plain), None, Some(1)).map(|x| (x.to, x.short)), Some((1, true)), "today's account");
    let first = r.place(&helper(Class::Plain), None).expect("short, but placed");
    assert!(first.to == 2 && first.short && first.before < 0.0 && first.after < first.before, "{first:?}");
    // a day-long pane at a point an hour takes P2 to -28, below P3's -4.4
    let pane = long(Class::Plain, 0.01);
    assert_eq!(r.place(&pane, None).map(|x| (x.to, x.short)), Some((2, true)));
    assert_eq!(r.place(&pane, None).map(|x| (x.to, x.short)), Some((3, true)), "the batch spreads");
    // an entry that holds it still wins over the least bad
    let b = [a[0].clone(), a[1].clone(), acct(4, 0.5, 0.0, 100.0)];
    let i = input(&b, &p[..2]);
    let mut r = Routing::of(&i, &evaluate(&i, &[Sched::STAY; 2]));
    assert_eq!(r.place_or(&helper(Class::Plain), None, Some(1)).map(|x| (x.to, x.short)), Some((4, false)), "today's account only when short");
}

/// Short, under balanced with Fable short: a plain newcomer goes to the
/// account with other-model week even where the Fable-only one would
/// last longer; when only Fable-only accounts are left other models keep
/// working, and the placement says so.
#[test]
fn sched_route_a_short_fleet_keeps_protection() {
    let mut a = [acct(5, 0.5, 0.5, 100.0), acct(6, 0.1, 0.0, 100.0)];
    // level 1 lends the plain class a little of P5's reserve
    a[0].spare = 0.1;
    let p = [pane(10, 5, true, 0.03, 0.0), pane(11, 6, false, 0.0, 0.05)];
    let mut i = input(&a, &p);
    i.limits = crate::sched::level2::Limits::BALANCED;
    let stay = [Sched::STAY; 2];
    let mut r = Routing::of(&i, &evaluate(&i, &stay));
    assert_eq!(r.line(), "fable=P5=-22.0 plain=P6=-110.0 others=-");
    assert_eq!(r.place_or(&helper(Class::Plain), None, Some(5)).map(|x| (x.to, x.short)), Some((6, true)), "not today's Fable-only account");
    assert!(!r.kept_off_all(Class::Plain));
    // steady prices Fable: P5's room after the helper, -22.2 points, beats P6's -110.2
    i.limits = crate::sched::level2::Limits::STEADY;
    assert_eq!(Routing::of(&i, &evaluate(&i, &stay)).place(&helper(Class::Plain), None).map(|x| x.to), Some(5));
    // only the Fable-only account left
    let i = Input { accounts: &a[..1], panes: &p[..1], limits: crate::sched::level2::Limits::BALANCED, ..i };
    let mut r = Routing::of(&i, &evaluate(&i, &[Sched::STAY]));
    assert!(r.kept_off_all(Class::Plain));
    assert_eq!(r.line(), "fable=P5=-22.0 plain=P5=-22.0 others=-");
    assert_eq!(r.clone().place(&helper(Class::Plain), None).map(|x| (x.to, x.short, x.fable_only)), Some((5, true, true)));
    assert_eq!(r.place(&helper(Class::Restricted), None).map(|x| (x.to, x.short, x.fable_only)), Some((5, true, false)), "a Fable newcomer may go there");
}

/// Short: a new pane or helper goes short, today's account or not,
/// unless today's account is one the table does not hold; a refused pane
/// goes short only to today's rule's pick, under protection too.
#[test]
fn sched_route_a_refused_pane_goes_short_only_where_today_s_rule_would() {
    let a = [acct(1, 0.3, 0.0, 100.0), acct(2, 0.2, 0.0, 100.0), acct(3, 0.1, 0.0, 100.0)];
    let p = [pane(10, 1, false, 0.0, 0.02), pane(11, 2, false, 0.0, 0.01), pane(12, 3, false, 0.0, 0.006)];
    let i = input(&a, &p);
    let r = Routing::of(&i, &evaluate(&i, &[Sched::STAY; 3]));
    let m = long(Class::Plain, 0.01);
    let to = |x: RefusedTo| if let RefusedTo::To(p) = x { Some((p.to, p.short)) } else { None };
    assert_eq!(r.clone().place_refused(&m, 1, 10, None), RefusedTo::Nowhere, "today's rule has nowhere");
    assert_eq!(to(r.clone().place_refused(&m, 1, 10, Some(3))), Some((3, true)));
    assert_eq!(r.clone().place_or(&m, None, None).map(|x| (x.to, x.short)), Some((2, true)), "a new pane still goes short");
    assert_eq!(r.clone().place_or(&m, None, Some(9)), None, "today's account is not in the table: today's rule places it");
    let mut b = i;
    b.limits = crate::sched::level2::Limits::BALANCED;
    let r = Routing::of(&b, &evaluate(&b, &[Sched::STAY; 3]));
    assert_eq!(to(r.clone().place_refused(&m, 1, 10, Some(3))), Some((3, true)), "unattended, protected, no entry: today's pick, short");
}

/// 2026-12-08 21:20Z: a plain pane refused on P2 was sent to P8, which
/// read 99% used and renewed first.  The feed rounds down, so 99% leaves
/// under a percent: P1, P5, P6 and P8 may have nothing left, and a
/// refused pane, a new pane or a helper goes to an account with room,
/// even when today's rule picks P8.  The readings are those logged with
/// the pane's next move; on them the order already put the accounts with
/// week beyond their Fable window first, so the next test is the one an
/// account at its last percent would win without the rule.
#[test]
fn sched_route_a_refused_pane_is_not_sent_to_an_account_at_its_last_percent() {
    let read = [(1, 0.01, 0.345, 53.3), (2, 0.0, 0.0, 119.3), (3, 0.26, 0.0, 103.3), (4, 0.0, 0.0, 65.3), (5, 0.01, 0.205, 28.3), (6, 0.01, 0.315, 55.3), (7, 0.92, 0.43, 150.3), (8, 0.01, 0.44, 7.3), (9, 0.89, 0.42, 124.3), (10, 0.96, 0.475, 157.3)];
    let a: Vec<Account> = read.iter().map(|&(id, r, f, t)| acct(id, r, f, t)).collect();
    let p = [pane(1, 2, false, 0.0, 0.000_74)];
    for lim in [crate::sched::level2::Limits::STEADY, crate::sched::level2::Limits::BALANCED] {
        let i = Input { limits: lim, ..input(&a, &p) };
        let r = Routing::of(&i, &plan(&i, None));
        for m in [long(Class::Plain, 0.000_74), helper(Class::Plain)] {
            let to = match r.clone().place_refused(&m, 2, 1, Some(8)) {
                RefusedTo::To(x) => Some(x.to),
                RefusedTo::Nowhere => None,
            };
            assert!(to.is_some_and(|t| ![1, 5, 6, 8].contains(&t)), "{} {m:?}: {to:?}", lim.profile.word());
            let new = r.clone().place_or(&m, None, Some(8)).map(|x| x.to);
            assert!(new.is_some_and(|t| ![1, 5, 6, 8].contains(&t)), "{} {m:?} as a newcomer: {new:?}", lim.profile.word());
        }
    }
}

/// An account at its last percent is still an entry when no other
/// account has room: P2 reads 99%, P4 is spent.
#[test]
fn sched_route_the_last_percent_is_used_when_nothing_else_is_left() {
    let a = [acct(2, 0.01, 0.0, 10.0), acct(4, 0.0, 0.0, 120.0)];
    let i = input(&a, &[]);
    let mut r = Routing::of(&i, &plan(&i, None));
    assert_eq!(r.order(Class::Plain), vec![2]);
    assert_eq!(r.place(&helper(Class::Plain), None).map(|x| x.to), Some(2));
}

/// An account read at 99% that renews inside the day would come first
/// (its room lapses soonest), and today's rule's pick would take a
/// newcomer no entry holds; at its last percent it is neither while
/// another account has room.
#[test]
fn sched_route_an_account_at_its_last_percent_is_no_entry_and_no_short_pick() {
    // plain: P8 reads 99% and renews in 7.3 h, P9 has half a week for 124 h
    let a = [acct(8, 0.01, 0.0, 7.3), acct(9, 0.5, 0.0, 124.3)];
    let i = input(&a, &[]);
    let r = Routing::of(&i, &plan(&i, None));
    assert_eq!(r.order(Class::Plain), vec![9]);
    assert_eq!(r.clone().place_or(&helper(Class::Plain), None, Some(8)).map(|x| x.to), Some(9));
    let to = match r.clone().place_refused(&helper(Class::Plain), 2, 1, Some(8)) {
        RefusedTo::To(x) => Some(x.to),
        RefusedTo::Nowhere => None,
    };
    assert_eq!(to, Some(9), "a refused pane");
    // Fable: P5's window reads 99% and renews in 3 h, P7's has 43 points
    let a = [acct(5, 0.3, 0.005, 3.0), acct(7, 0.9, 0.43, 150.0)];
    let i = input(&a, &[]);
    let r = Routing::of(&i, &plan(&i, None));
    assert_eq!(r.order(Class::Restricted), vec![7]);
    assert_eq!(r.clone().place(&helper(Class::Restricted), None).map(|x| x.to), Some(7));
    // short: no entry holds a day at a point an hour; today's P8 is passed over
    let a = [acct(8, 0.01, 0.0, 30.0), acct(9, 0.02, 0.0, 124.3)];
    let i = input(&a, &[]);
    let r = Routing::of(&i, &plan(&i, None));
    assert_eq!(r.clone().place_or(&long(Class::Plain, 0.01), None, Some(8)).map(|x| (x.to, x.short)), Some((9, true)));
}
