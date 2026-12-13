//! A codex number logged in to another account: the week and balance a
//! pane's rollout read there before are dropped, a codex started before
//! the change adds nothing more under it, and one started after it is
//! the new login's.

use super::super::{CodexAlloc, PaneIn, Snapshot};
use crate::plugins::codex::alloc_decide::quant;
use crate::plugins::codex::alloc_tests::{H, accounts, append, iso, world};
use crate::plugins::usage::login_read::signed_in::CodexLogin;

const AT: i64 = 1_795_820_000;
const RENEWS: i64 = AT + 100 * H;

/// A rollout's reading of its account's week and credits balance.
fn reading(at: i64, used_percent: f64) -> String {
    format!(
        r#"{{"timestamp":"{}","type":"event_msg","payload":{{"type":"token_count","info":{{"last_token_usage":{{"input_tokens":1000,"cached_input_tokens":0,"output_tokens":10}}}},"rate_limits":{{"primary":{{"used_percent":{used_percent},"window_minutes":10080,"resets_at":{RENEWS}}},"secondary":null,"credits":{{"has_credits":true,"unlimited":false,"balance":"100.0"}},"individual_limit":null,"spend_control_reached":null,"rate_limit_reached_type":null}}}}}}"#,
        iso(at)
    )
}

fn on_two(rollout: &std::path::Path, sid: u64, started_at: i64, now: i64) -> Snapshot {
    let pane = PaneIn { sid, profile: 2, started_at, rollout: Some(rollout.to_path_buf()), idle: false, helper: false, restricted: false, bound: true, peer: Default::default() };
    Snapshot { now, feed_at: Some(now), accounts: accounts(now), panes: vec![pane] }
}

fn at(n: u8, who: &str) -> (u8, CodexLogin) {
    (n, CodexLogin::Id(who.to_string()))
}

#[test]
fn codex_another_login_at_a_number_does_not_carry_the_last_one_s_readings() {
    let old = world("codex-logins-old");
    let mut a = CodexAlloc::new(old.dir.clone());
    assert!(a.logins(&[at(1, "a"), at(2, "b")], AT - 600).is_empty(), "first seen: nothing to forget");
    append(&old.rollout, &[reading(AT - 300, 90.0)]);
    a.observe(&on_two(&old.rollout, 7, AT - 3600, AT - 200));
    assert_eq!(a.limits.get(&2).map(|l| l.1), Some(0.9));
    assert!(a.credit_seen.balance(2).is_some());

    let log = a.logins(&[at(1, "a"), at(2, "c")], AT);
    assert_eq!(log, [("codex.alloc.login_changed", "profile=2 why=another_login".to_string())]);
    assert!(!a.limits.contains_key(&2) && a.credit_seen.balance(2).is_none(), "the old login's week and balance are gone");
    // the codex started before the change still runs on the old login
    append(&old.rollout, &[reading(AT + 60, 95.0)]);
    a.observe(&on_two(&old.rollout, 7, AT - 3600, AT + 120));
    assert!(!a.limits.contains_key(&2), "{:?}", a.limits.get(&2));
    // so the plan reads number 2 from the feed's row of the new login
    let feed = accounts(AT + 120).into_iter().find(|x| x.profile == 2).unwrap();
    let q = quant(&feed, a.limits.get(&2).copied(), AT + 120, 0.0);
    assert!((q.r - 0.9).abs() < 1e-9, "{q:?}");

    // a codex started after the change is the new login's
    let new = world("codex-logins-new");
    append(&new.rollout, &[reading(AT + 200, 20.0)]);
    a.observe(&on_two(&new.rollout, 8, AT + 100, AT + 240));
    assert_eq!(a.limits.get(&2).map(|l| l.1), Some(0.2));

    let log = a.logins(&[at(1, "a")], AT + 300);
    assert_eq!(log, [("codex.alloc.login_changed", "profile=2 why=gone".to_string())]);
    assert!(!a.limits.contains_key(&2) && a.credit_seen.balance(2).is_none());
}

/// A codex started after the last read that saw the old login, but
/// before the read that saw the new one, is the new login's.
#[test]
fn codex_a_codex_started_between_the_reads_is_the_new_login_s() {
    let w = world("codex-logins-gap");
    let mut a = CodexAlloc::new(w.dir.clone());
    a.logins(&[at(2, "b")], AT - 1200);
    // the same list again, read at AT - 60: the old login was still there then
    a.logins(&[at(2, "b")], AT - 60);
    let log = a.logins(&[at(2, "c")], AT);
    assert_eq!(log, [("codex.alloc.login_changed", "profile=2 why=another_login".to_string())]);
    assert!(!a.of_this_login(2, AT - 61), "started while the old login was read");
    assert!(a.of_this_login(2, AT - 30), "started between the reads");
    append(&w.rollout, &[reading(AT + 10, 30.0)]);
    a.observe(&on_two(&w.rollout, 9, AT - 30, AT + 20));
    assert_eq!(a.limits.get(&2).map(|l| l.1), Some(0.3), "its readings are kept");
}

/// A login that cannot be read keeps what the number holds; a logout
/// or another id forgets it.
#[test]
fn codex_an_unreadable_login_forgets_nothing() {
    let w = world("codex-logins-unread");
    let mut a = CodexAlloc::new(w.dir.clone());
    a.logins(&[at(2, "b")], AT - 600);
    append(&w.rollout, &[reading(AT - 300, 90.0)]);
    a.observe(&on_two(&w.rollout, 7, AT - 3600, AT - 200));
    assert_eq!(a.limits.get(&2).map(|l| l.1), Some(0.9));

    for (i, unknown) in [CodexLogin::Unread, CodexLogin::NoId].into_iter().enumerate() {
        let log = a.logins(&[(2, unknown.clone())], AT + i as i64 * 60);
        assert!(log.is_empty(), "{unknown:?}: {log:?}");
        assert_eq!(a.limits.get(&2).map(|l| l.1), Some(0.9), "{unknown:?}");
        assert!(a.credit_seen.balance(2).is_some(), "{unknown:?}");
    }
    // read again with the same login: still the same login, nothing dropped
    assert!(a.logins(&[at(2, "b")], AT + 180).is_empty());
    assert!(a.of_this_login(2, AT - 3600));
    assert_eq!(a.limits.get(&2).map(|l| l.1), Some(0.9));

    let log = a.logins(&[(2, CodexLogin::Out)], AT + 240);
    assert_eq!(log, [("codex.alloc.login_changed", "profile=2 why=logged_out".to_string())]);
    assert!(!a.limits.contains_key(&2) && a.credit_seen.balance(2).is_none());
}

/// A codex started before a logout still runs on the old login: what
/// its rollout reads after the logout, and after the next login of
/// another account, is not counted for the number.  The same after the
/// number is gone and comes back.
#[test]
fn codex_an_old_login_s_codex_adds_nothing_after_a_logout_or_the_number_gone() {
    for (tag, none) in [("out", vec![(2, CodexLogin::Out)]), ("gone", vec![])] {
        let w = world(&format!("codex-logins-{tag}"));
        let mut a = CodexAlloc::new(w.dir.clone());
        a.logins(&[at(2, "b")], AT - 600);
        append(&w.rollout, &[reading(AT - 300, 90.0)]);
        a.observe(&on_two(&w.rollout, 7, AT - 3600, AT - 200));
        assert_eq!(a.limits.get(&2).map(|l| l.1), Some(0.9), "{tag}");

        assert_eq!(a.logins(&none, AT).len(), 1, "{tag}");
        assert!(a.logins(&none, AT + 60).is_empty(), "{tag}: said once");
        append(&w.rollout, &[reading(AT + 90, 95.0)]);
        a.observe(&on_two(&w.rollout, 7, AT - 3600, AT + 100));
        assert!(!a.limits.contains_key(&2), "{tag}: no login there: {:?}", a.limits.get(&2));

        assert!(a.logins(&[at(2, "c")], AT + 120).is_empty(), "{tag}: forgotten already");
        assert!(!a.of_this_login(2, AT - 3600), "{tag}");
        append(&w.rollout, &[reading(AT + 150, 96.0)]);
        a.observe(&on_two(&w.rollout, 7, AT - 3600, AT + 160));
        assert!(!a.limits.contains_key(&2) && a.credit_seen.balance(2).is_none(), "{tag}: the old codex writes under c");

        // a codex started after the last read that saw nobody is c's
        assert!(a.of_this_login(2, AT + 60) && !a.of_this_login(2, AT + 59), "{tag}");
        let new = world(&format!("codex-logins-{tag}-new"));
        append(&new.rollout, &[reading(AT + 170, 10.0)]);
        a.observe(&on_two(&new.rollout, 8, AT + 100, AT + 180));
        assert_eq!(a.limits.get(&2).map(|l| l.1), Some(0.1), "{tag}");
    }
}

/// A feed balance written before its number's login changed is the
/// last login's: the pass that forgot it does not put it back.
#[test]
fn codex_a_feed_balance_from_before_the_login_changed_is_left_out() {
    let w = world("codex-logins-feed");
    let mut a = CodexAlloc::new(w.dir.clone());
    a.logins(&[at(2, "b")], AT - 600);
    a.feed_balances(AT - 650, vec![(2, 80.0)], &accounts(AT), AT);
    assert_eq!(a.credit_seen.balance(2), Some((AT - 650, 80.0)));

    a.logins(&[at(2, "c")], AT);
    assert!(a.credit_seen.balance(2).is_none());
    a.feed_balances(AT - 650, vec![(2, 80.0)], &accounts(AT), AT);
    assert!(a.credit_seen.balance(2).is_none(), "written while b was logged in");
    a.feed_balances(AT - 610, vec![(2, 80.0)], &accounts(AT), AT);
    assert!(a.credit_seen.balance(2).is_none(), "written before the last read that saw b");
    a.feed_balances(AT + 30, vec![(2, 40.0)], &accounts(AT + 30), AT + 30);
    assert_eq!(a.credit_seen.balance(2), Some((AT + 30, 40.0)), "written after: c's");
}
