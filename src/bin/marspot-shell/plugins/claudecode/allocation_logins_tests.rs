use marspot_term::id_hash::IdMap;

use super::*;
use crate::plugins::claudecode::allocation_inputs::Snapshot;

const NOW: i64 = 1_795_716_000;

#[test]
fn allocation_another_login_at_a_number_starts_its_burn_again() {
    let d = marspot_term::test_env::TempDir::new("alloc-logins");
    let mut a = Allocation::new(d.join("alloc_events"));
    let at = |n: u8, who: &str| (n, Some(who.to_string()));
    assert!(a.logins(&[at(9, "a"), at(10, "b")], NOW).is_empty());
    for p in [9, 10] {
        let s = a.slopes.entry(p).or_default();
        s.0.note(0, 0.1, 5400);
        s.0.note(1200, 0.2, 5400);
    }
    assert!(a.logins(&[at(9, "a"), (10, None)], NOW).is_empty(), "logged out only");
    let log = a.logins(&[at(9, "a"), at(10, "c")], NOW);
    assert_eq!(log, [("alloc.login_changed", "profile=10 why=another_login".to_string())]);
    assert!(a.slopes.contains_key(&9) && !a.slopes.contains_key(&10));
    let log = a.logins(&[at(10, "c")], NOW);
    assert_eq!(log, [("alloc.login_changed", "profile=9 why=gone".to_string())]);
    assert!(a.slopes.is_empty());
}

/// An account's reading: week used, when it renews, when it was read.
fn account(profile: u8, week: f64, renews: i64, measured_at: i64) -> AccountIn {
    AccountIn { profile, week_used: week, fable_used: Some(week), fable_known: true, week_renews: renews, fable_renews: renews, open: week < 1.0, measured_at, supply: Vec::new(), five: None }
}

/// One scan as the worker runs it: the logins, then the readings; the
/// lines it logged.
fn scan(a: &mut Allocation, now: i64, logins: &[(u8, &str)], mut accounts: Vec<AccountIn>) -> Vec<(&'static str, String)> {
    let profiles: Vec<(u8, Option<String>)> = logins.iter().map(|(p, w)| (*p, Some(w.to_string()))).collect();
    let mut lines = a.logins(&profiles, now);
    lines.extend(a.settled(&mut accounts, now));
    a.record_more(&Snapshot { now, feed_at: Some(now), accounts, panes: Vec::new(), live: Vec::new(), refused_five: Vec::new() }, &IdMap::default());
    lines
}

fn line(kind: &'static str, words: String) -> (&'static str, String) {
    (kind, words)
}

fn rows(a: &Allocation, kind: &str) -> Vec<(u8, String)> {
    a.events.read_since(NOW - 10, NOW + 86_400).into_iter().filter(|e| e.kind == kind).map(|e| (e.profile.unwrap(), e.detail)).collect()
}

/// Number 1 is logged in at one account after another between two feed
/// reads: each time its config names another address, the row the feed
/// has for that address was read under another number before the
/// change, so number 1 writes no reading and ends no cycle until the
/// feed reads it again; then its new account's reading is written.
#[test]
fn allocation_a_number_whose_login_changed_writes_no_reading_until_the_feed_reads_it_again() {
    let d = marspot_term::test_env::TempDir::new("alloc-logins-reading");
    let mut a = Allocation::new(d.join("alloc_events"));
    let (r1, r7, r8) = (NOW + 9 * 3600, NOW + 3 * 86_400, NOW + 4 * 86_400);
    let read_at = NOW - 100;
    scan(&mut a, NOW, &[(1, "one"), (7, "seven"), (8, "eight")], vec![account(1, 1.0, r1, read_at), account(7, 1.0, r7, read_at), account(8, 0.4, r8, read_at)]);
    assert_eq!(rows(&a, "reading").len(), 3);
    // the same feed, number 1 now naming seven's address and then eight's
    scan(&mut a, NOW + 40, &[(1, "seven"), (7, "seven"), (8, "eight")], vec![account(1, 1.0, r7, read_at), account(8, 0.4, r8, read_at)]);
    scan(&mut a, NOW + 80, &[(1, "eight"), (7, "seven"), (8, "eight")], vec![account(1, 0.4, r8, read_at), account(7, 1.0, r7, read_at)]);
    scan(&mut a, NOW + 120, &[(1, "one"), (7, "seven"), (8, "eight")], vec![account(1, 1.0, r1, read_at), account(7, 1.0, r7, read_at), account(8, 0.4, r8, read_at)]);
    assert_eq!(rows(&a, "reading").iter().filter(|r| r.0 == 1).count(), 1, "{:?}", rows(&a, "reading"));
    assert!(rows(&a, "expiry").is_empty(), "{:?}", rows(&a, "expiry"));
    // the next feed reads number 1 under the login it has now
    scan(&mut a, NOW + 300, &[(1, "one"), (7, "seven"), (8, "eight")], vec![account(1, 1.0, r1, NOW + 295)]);
    let ones: Vec<_> = rows(&a, "reading").into_iter().filter(|r| r.0 == 1).collect();
    assert_eq!(ones.len(), 2, "{ones:?}");
    assert!(ones[1].1.ends_with(&format!("measured_at={}", NOW + 295)), "{ones:?}");
    assert!(rows(&a, "expiry").is_empty());
}

/// A number seen for the first time is not a change: the feed's reading
/// from before the shell started is written.
#[test]
fn allocation_a_login_first_seen_is_settled() {
    let d = marspot_term::test_env::TempDir::new("alloc-logins-first");
    let mut a = Allocation::new(d.join("alloc_events"));
    scan(&mut a, NOW, &[(3, "three")], vec![account(3, 0.5, NOW + 3600, NOW - 200)]);
    assert_eq!(rows(&a, "reading").len(), 1);
}

/// Number 1's login changes and the feed never reads it again (its new
/// login fails to read): after three feed passes it is planned again on
/// the reading the feed has, rather than left out until a restart.  The
/// hold logs one line when it starts and one when it ends, none on the
/// scans between.
#[test]
fn allocation_a_number_whose_login_changed_is_planned_again_after_three_feed_passes() {
    assert_eq!(HOLD_S, 3 * 300);
    let d = marspot_term::test_env::TempDir::new("alloc-logins-bound");
    let mut a = Allocation::new(d.join("alloc_events"));
    let (read_at, changed) = (NOW - 100, NOW + 40);
    scan(&mut a, NOW, &[(1, "one")], vec![account(1, 0.3, NOW + 86_400, read_at)]);
    let lines = scan(&mut a, changed, &[(1, "two")], vec![account(1, 0.5, NOW + 2 * 86_400, read_at)]);
    assert_eq!(lines, [line("alloc.login_changed", "profile=1 why=another_login".into()), line("alloc.login_held", format!("profile=1 until={}", changed + HOLD_S))]);
    assert_eq!(rows(&a, "reading").len(), 1, "held");
    let lines = scan(&mut a, changed + HOLD_S - 1, &[(1, "two")], vec![account(1, 0.5, NOW + 2 * 86_400, read_at)]);
    assert!(lines.is_empty(), "{lines:?}");
    assert_eq!(rows(&a, "reading").len(), 1, "still held");
    let lines = scan(&mut a, changed + HOLD_S, &[(1, "two")], vec![account(1, 0.5, NOW + 2 * 86_400, read_at)]);
    assert_eq!(lines, [line("alloc.login_settled", format!("profile=1 why=unread held_s={HOLD_S}"))]);
    assert_eq!(rows(&a, "reading").len(), 2, "planned again: {:?}", rows(&a, "reading"));
    assert!(scan(&mut a, changed + HOLD_S + 300, &[(1, "two")], vec![account(1, 0.5, NOW + 2 * 86_400, read_at)]).is_empty());
}

/// Read again under the new login, the number is planned at once and
/// says so.
#[test]
fn allocation_a_held_number_read_again_says_it_is_settled() {
    let d = marspot_term::test_env::TempDir::new("alloc-logins-read");
    let mut a = Allocation::new(d.join("alloc_events"));
    scan(&mut a, NOW, &[(1, "one")], vec![account(1, 0.3, NOW + 86_400, NOW - 100)]);
    scan(&mut a, NOW + 40, &[(1, "two")], vec![account(1, 0.5, NOW + 2 * 86_400, NOW - 100)]);
    let lines = scan(&mut a, NOW + 300, &[(1, "two")], vec![account(1, 0.5, NOW + 2 * 86_400, NOW + 290)]);
    assert_eq!(lines, [line("alloc.login_settled", "profile=1 why=read_again held_s=260".into())]);
}
