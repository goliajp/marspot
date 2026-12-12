//! Accounts come and go while the shell runs: nine, a tenth logged in,
//! P5 from the middle removed, then three more for twelve.  The scan
//! worker's allocation follows at the next scan, with no restart and
//! nothing that counts the accounts or names their numbers.

use std::collections::BTreeSet;

use marspot::cc_usage::{CcAccount, CcUsage};

use super::*;
use crate::plugins::allocation::Class;
use crate::plugins::claudecode::allocation_inputs::{PaneIn, Snapshot, accounts_of};
use crate::plugins::claudecode::allocation_view::View;
use crate::plugins::claudecode::quota::Move;
use crate::plugins::claudecode::rooms::rooms_for;

const NOW: i64 = 1_795_716_000;
const H: i64 = 3600;

/// What each account has used of its week.  P5 has used nothing and
/// renews first: while it is there it is where a refused pane goes.
fn used(n: u8) -> f64 {
    if n == 5 { 0.0 } else { 0.3 + f64::from(n) / 100.0 }
}

fn row(n: u8, now: i64) -> CcAccount {
    let renews = if n == 5 { NOW + 30 * H } else { NOW + 100 * H + i64::from(n) * H };
    CcAccount {
        name: format!("Claude {n}"),
        email: format!("p{n}"),
        status: "allowed".into(),
        util_5h: None,
        util_7d: Some(used(n)),
        reset_5h: None,
        reset_7d: Some(renews),
        model_limits: Vec::new(),
        collected_at: now - 5,
        limits_as_of: None,
        as_of_5h: None,
        as_of_7d: None,
        tier: "default_claude_max_20x".into(),
        login: Default::default(),
        read_at_profile: None,
        account_id: None,
    }
}

fn mail(n: u8) -> Option<String> {
    Some(format!("p{n}"))
}

/// The pane on P1, refused there.
fn refused(now: i64) -> PaneIn {
    PaneIn { sid: 1, profile: 1, number: 1, class: Class::Plain, marked_at: None, refused_at: Some(now - 1), resting: true, helper: false, out: true, transcript: None, session: None, cwd: None }
}

/// One scan with the accounts `ns` on this machine; the feed still has
/// a row for every account it ever read, a removed one's too.
fn scan(a: &mut Allocation, ns: &[u8], now: i64) -> (View, Vec<(u8, crate::plugins::claudecode::quota::Room)>) {
    let profiles: Vec<(u8, Option<String>)> = ns.iter().map(|n| (*n, mail(*n))).collect();
    let feed = CcUsage { generated_at: now, accounts: (1..=13).map(|n| row(n, now)).collect() };
    a.logins(&profiles, now);
    let mut accounts = accounts_of(&profiles, &[], &feed, now);
    a.settled(&mut accounts, now);
    let snap = Snapshot { now, feed_at: Some(now), accounts, panes: vec![refused(now)], live: vec![1], refused_five: Vec::new() };
    a.observe(&snap);
    let rooms = rooms_for(ns, &feed.accounts, mail, now);
    (a.view.clone().expect("a view"), rooms)
}

#[test]
fn allocation_accounts_added_and_removed_are_planned_without_a_restart() {
    let d = marspot_term::test_env::TempDir::new("alloc-accounts");
    let mut a = Allocation::new(d.join("alloc_events"));
    let nine: Vec<u8> = (1..=9).collect();
    let ten: Vec<u8> = (1..=10).collect();
    let without_five: Vec<u8> = ten.iter().copied().filter(|n| *n != 5).collect();
    let twelve: Vec<u8> = without_five.iter().copied().chain(11..=13).collect();
    assert_eq!(twelve.len(), 12);
    let steps: [(&[u8], Option<u8>); 4] = [(&nine, Some(5)), (&ten, Some(5)), (&without_five, None), (&twelve, None)];
    for (i, (ns, to)) in steps.iter().enumerate() {
        let now = NOW + 60 * i as i64;
        let (view, rooms) = scan(&mut a, ns, now);
        let planned: Vec<u8> = view.accounts.iter().map(|q| q.id).collect();
        assert_eq!(planned, *ns, "step {i}: the accounts in the plan");
        let total: f64 = view.accounts.iter().map(|q| q.r).sum();
        let theirs: f64 = ns.iter().map(|n| 1.0 - used(*n)).sum();
        assert!((total - theirs).abs() < 1e-9, "step {i}: the plan sees {total} of the week, the accounts hold {theirs}");
        let slopes: BTreeSet<u8> = a.slopes.keys().copied().collect();
        assert_eq!(slopes, ns.iter().copied().collect(), "step {i}: burn kept for the accounts there only");
        let (moved, _) = view.must_move(&rooms, 1, 1, Class::Plain);
        let Move::To(target) = moved else { panic!("step {i}: the refused pane stays: {moved:?}") };
        assert!(ns.contains(&target), "step {i}: sent to P{target}, which is not here");
        let clicked = view.by_hand(&rooms, 1, 1, Class::Plain, None).map(|(t, _)| t);
        match to {
            Some(to) => assert_eq!(target, *to, "step {i}"),
            None => {
                assert_ne!(target, 5, "step {i}: sent to the removed account");
                assert_ne!(clicked, Some(5), "step {i}: a badge click to the removed account");
            }
        }
    }
    // what the removed account read and did leaves the others as a
    // shell started now with the same accounts plans them
    let mut fresh = Allocation::new(d.join("fresh_events"));
    let now = NOW + 60 * 3;
    let (view, _) = scan(&mut fresh, &twelve, now);
    let (again, _) = scan(&mut a, &twelve, now);
    assert_eq!(again.accounts, view.accounts);
    let events = a.events.read_since(NOW - 10, NOW + 86_400);
    let after = events.iter().filter(|e| e.at >= NOW + 120 && e.kind == "would_move");
    assert!(after.clone().all(|e| !e.detail.contains("to=P5 ")), "{:?}", after.map(|e| &e.detail).collect::<Vec<_>>());
}
