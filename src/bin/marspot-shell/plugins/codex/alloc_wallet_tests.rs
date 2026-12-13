//! The credits facts read off the rollouts: a spend for each drop of the
//! balance once the week is used up, a drop nothing explains otherwise,
//! none for a balance that does not read, and none twice.
//!
//! `codex-credits-cross.jsonl` is one pane's account going from 99% to
//! 100% of its week and then spending, as a rollout writes it: its
//! `token_count` lines, a cut-down `turn_context` first.

use super::alloc::{CodexAlloc, PaneIn, Snapshot};
use super::alloc_tests::{H, accounts, append, iso, rows, world};
use crate::plugins::usage::wallets;
use marspot_agent::types::wallet::Lot;

const CROSS: &str = include_str!("fixtures/codex-credits-cross.jsonl");
const RENEWS: i64 = 1_796_051_701;
/// Just after the fixture's last line.
const AFTER: i64 = 1_795_820_063;

fn pane(rollout: &std::path::Path, started_at: i64) -> PaneIn {
    PaneIn { sid: 487, profile: 2, started_at, rollout: Some(rollout.to_path_buf()), idle: false, helper: false, restricted: false, bound: true, peer: Default::default() }
}

fn snap(rollout: &std::path::Path, now: i64, started_at: i64) -> Snapshot {
    Snapshot { now, feed_at: Some(now), accounts: accounts(now), panes: vec![pane(rollout, started_at)] }
}

fn reading(at: i64, used_percent: f64, balance: &str) -> String {
    format!(
        r#"{{"timestamp":"{}","type":"event_msg","payload":{{"type":"token_count","info":{{"last_token_usage":{{"input_tokens":1000,"cached_input_tokens":0,"output_tokens":10}}}},"rate_limits":{{"primary":{{"used_percent":{used_percent},"window_minutes":10080,"resets_at":{}}},"secondary":null,"credits":{{"has_credits":true,"unlimited":false,"balance":{balance}}},"individual_limit":null,"spend_control_reached":null,"rate_limit_reached_type":null}}}}}}"#,
        iso(at),
        // a second either way, as the real records jitter
        RENEWS + at % 2
    )
}

fn amounts(dir: &std::path::Path, kind: &str) -> Vec<String> {
    rows(dir, kind).iter().map(|f| f[6].split(' ').next().unwrap().to_string()).collect()
}

#[test]
fn a_week_running_out_and_the_balance_falling_makes_one_spend_per_drop() {
    let w = world("codex-wallet-cross");
    let mut a = CodexAlloc::new(w.dir.clone());
    a.observe(&snap(&w.rollout, AFTER - 600, 0));
    let lines: Vec<String> = CROSS.lines().map(str::to_string).collect();
    append(&w.rollout, &lines);
    a.observe(&snap(&w.rollout, AFTER, 0));

    let want = ["amount=1.731320", "amount=1.118640", "amount=1.203760", "amount=1.274960", "amount=0.542160", "amount=0.675320"];
    assert_eq!(amounts(&w.dir, "spend"), want);
    assert!(rows(&w.dir, "wallet_drop").is_empty(), "the week was used up at every drop");
    let spends = rows(&w.dir, "spend");
    let sum: f64 = spends.iter().map(|f| f[6].split(' ').next().unwrap()["amount=".len()..].parse::<f64>().unwrap()).sum();
    assert!((sum - (59_775.634_925 - 59_769.088_765)).abs() < 1e-6, "the spends add up to the balance's drop: {sum}");
    let first = &spends[0];
    assert_eq!((first[2].as_str(), first[4].as_str()), ("487", "2"));
    assert!(first[6].contains("balance=59773.903605") && first[6].contains("model=gpt-6.2-astra") && first[6].contains(" in="), "{}", first[6]);

    let (_, view) = wallets::all("codex").into_iter().find(|(p, _)| *p == 2).expect("published");
    assert!((view.balance - 59_769.088_765).abs() < 1e-6 && view.week_full && view.spending(AFTER));
    assert!((view.spent_24h - sum).abs() < 1e-6 && view.last_spend == Some(view.at), "{view:?}");
    // the first balance seen, after 2026-11-13, is a lot ending 180 days on at the latest
    let lot = view.lot.clone().expect("a lot");
    let first_seen = lot.expires_at - 180 * 86_400;
    assert!((lot.amount - 59_775.634_925).abs() < 1e-6 && lot.bound == "latest" && lot.seen_by.as_deref() == Some("marspot") && first_seen < AFTER, "{lot:?}");
    let lots = || std::fs::read_to_string(w.dir.parent().unwrap().join("credit_lots.tsv")).unwrap();
    assert_eq!(lots(), format!("{first_seen}\t2\t59775.634925\t{}\tlatest\tmarspot\t{AFTER}\n", lot.expires_at));

    // a restart reads the tail again and writes none of it twice
    let mut again = CodexAlloc::new(w.dir.clone());
    again.observe(&snap(&w.rollout, AFTER + 60, 0));
    assert_eq!(rows(&w.dir, "spend").len(), 6);
    append(&w.rollout, &[reading(AFTER + 100, 100.0, r#""59768.0887650000""#)]);
    again.observe(&snap(&w.rollout, AFTER + 120, 0));
    assert_eq!(amounts(&w.dir, "spend").last().map(String::as_str), Some("amount=1.000000"), "it goes on from the last balance");
    assert_eq!(lots().lines().count(), 1, "the lot is written once, a restart reads it back");
    let (_, view) = wallets::all("codex").into_iter().find(|(p, _)| *p == 2).unwrap();
    assert_eq!(view.lot, Some(lot));
}

#[test]
fn a_drop_with_the_week_not_used_up_is_a_wallet_drop_and_no_spend() {
    let w = world("codex-wallet-drop");
    let now = 1_795_900_000;
    let mut a = CodexAlloc::new(w.dir.clone());
    a.observe(&snap(&w.rollout, now - 600, now - H));
    append(&w.rollout, &[reading(now - 300, 37.0, r#""100.0""#), reading(now - 200, 38.0, r#""98.5""#), reading(now - 100, 38.0, r#""98.5""#)]);
    a.observe(&snap(&w.rollout, now, now - H));
    assert!(rows(&w.dir, "spend").is_empty());
    assert_eq!(amounts(&w.dir, "wallet_drop"), ["amount=1.500000"]);
    assert!(rows(&w.dir, "wallet_drop")[0][6].ends_with("week=0.38"));
}

#[test]
fn a_balance_that_does_not_read_is_no_reading() {
    let w = world("codex-wallet-null");
    let now = 1_795_900_000;
    let mut a = CodexAlloc::new(w.dir.clone());
    a.observe(&snap(&w.rollout, now - 600, now - H));
    append(&w.rollout, &[reading(now - 300, 100.0, r#""100.0""#), reading(now - 200, 100.0, "null"), reading(now - 100, 100.0, r#""99.0""#)]);
    a.observe(&snap(&w.rollout, now, now - H));
    assert_eq!(amounts(&w.dir, "spend"), ["amount=1.000000"], "the drop is counted from the last balance that read");
    let (_, view) = wallets::all("codex").into_iter().find(|(p, _)| *p == 2).expect("published");
    assert_eq!(view.balance, 99.0);
}

#[test]
fn a_week_that_renews_is_measured_once() {
    let w = world("codex-wallet-period");
    let now = 1_795_900_000;
    let mut a = CodexAlloc::new(w.dir.clone());
    a.observe(&snap(&w.rollout, now - 600, now - 10 * H));
    let mut lines = vec![reading(now - 500, 10.0, r#""500.0""#), reading(now - 400, 60.0, r#""500.0""#), reading(now - 300, 100.0, r#""300.0""#)];
    // the same account a week on: its renewal has moved
    lines.push(reading(now - 200, 1.0, r#""300.0""#).replace(&format!("{RENEWS}"), &format!("{}", RENEWS + 7 * 24 * H)));
    append(&w.rollout, &lines);
    a.observe(&snap(&w.rollout, now, now - 10 * H));
    let text = std::fs::read_to_string(w.dir.parent().unwrap().join("per_point.tsv")).expect("the week that ended is written");
    let f: Vec<&str> = text.lines().next().unwrap().split('\t').collect();
    assert_eq!(text.lines().count(), 1);
    // 90 points measured before (10% to 100%), 200 credits after, a "-" model for want of a turn_context
    assert_eq!((f[1], f[3], f[4], f[6]), ("2", "-", "90.00", "200.000000"));
    assert_eq!(rows(&w.dir, "spend").len(), 1);
}

/// The ended week's credits over its cost after the week ran out, as
/// written to `per_point.tsv`.
fn credits_per_dollar(dir: &std::path::Path) -> f64 {
    let text = std::fs::read_to_string(dir.parent().unwrap().join("per_point.tsv")).expect("the week that ended is written");
    let f: Vec<&str> = text.lines().next().unwrap().split('\t').collect();
    f[6].parse::<f64>().unwrap() / f[7].parse::<f64>().unwrap()
}

#[test]
fn a_restart_reading_the_tail_again_does_not_lower_per_point() {
    let now = 1_795_900_000;
    let week = [reading(now - 500, 10.0, r#""500.0""#), reading(now - 400, 60.0, r#""500.0""#), reading(now - 300, 100.0, r#""400.0""#)];
    let later = reading(now - 250, 100.0, r#""300.0""#);
    let next = reading(now + 100, 1.0, r#""300.0""#).replace(&format!("{RENEWS}"), &format!("{}", RENEWS + 7 * 24 * H));
    let mut got = Vec::new();
    for restart in [false, true] {
        let w = world(if restart { "codex-wallet-restart" } else { "codex-wallet-straight" });
        let mut a = CodexAlloc::new(w.dir.clone());
        a.observe(&snap(&w.rollout, now - 600, now - 10 * H));
        append(&w.rollout, &week);
        a.observe(&snap(&w.rollout, now, now - 10 * H));
        // a spend within five minutes of the week's last save: the saved week does not have it
        append(&w.rollout, std::slice::from_ref(&later));
        a.observe(&snap(&w.rollout, now + 60, now - 10 * H));
        if restart {
            a = CodexAlloc::new(w.dir.clone());
            a.observe(&snap(&w.rollout, now + 90, now - 10 * H));
        }
        append(&w.rollout, std::slice::from_ref(&next));
        a.observe(&snap(&w.rollout, now + 120, now - 10 * H));
        assert_eq!(rows(&w.dir, "spend").len(), 2);
        got.push(credits_per_dollar(&w.dir));
    }
    assert!((got[0] - got[1]).abs() < 1e-6 * got[0], "the reading read again counts on neither side: {got:?}");
}

#[test]
fn an_accounts_lot_is_dated_from_its_first_balance_in_the_shared_rollouts() {
    let w = world("codex-wallet-lot-scan");
    let home = w.dir.parent().unwrap().join("home").join(".codex-profile-2");
    let day = home.join("sessions").join("2026").join("09").join("27");
    std::fs::create_dir_all(&day).unwrap();
    std::fs::write(home.join("auth.json"), r#"{"tokens":{"account_id":"acct-test-1"}}"#).unwrap();
    std::fs::write(day.join("rollout-grant.jsonl"), include_str!("fixtures/codex-credits-grant.jsonl")).unwrap();
    let mut a = CodexAlloc::new(w.dir.clone());
    a.observe(&snap(&w.rollout, AFTER - 600, 0));
    append(&w.rollout, &CROSS.lines().map(str::to_string).collect::<Vec<_>>());
    a.observe(&snap(&w.rollout, AFTER, 0));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while a.wallets.lots.scanning() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    a.observe(&snap(&w.rollout, AFTER + 60, 0));
    let (_, view) = wallets::all("codex").into_iter().find(|(p, _)| *p == 2).expect("published");
    // 2026-09-30 11:05:21 UTC, seen before 2026-11-13: twelve months
    let want = Lot { amount: 62_500.0, expires_at: 1_822_302_321, bound: "latest".into(), seen_by: Some("rollout".into()) };
    assert_eq!(view.lot, Some(want.clone()));
    let text = std::fs::read_to_string(w.dir.parent().unwrap().join("credit_lots.tsv")).unwrap();
    let by: Vec<&str> = text.lines().map(|l| l.split('\t').nth(5).unwrap()).collect();
    assert_eq!(by, ["marspot", "rollout"], "marspot's own first sight stays its own line: {text}");
    assert!(text.lines().nth(1).unwrap().starts_with("1790766321\t2\t62500.000000\t1822302321\tlatest\trollout\t"), "{text}");

    // a restart takes the same lot and scans no more
    let mut again = CodexAlloc::new(w.dir.clone());
    again.observe(&snap(&w.rollout, AFTER + 120, 0));
    assert!(!again.wallets.lots.scanning());
    let (_, view) = wallets::all("codex").into_iter().find(|(p, _)| *p == 2).unwrap();
    assert_eq!(view.lot, Some(want));
}

/// Two panes on one account: a reply that carries the balance from
/// before the other pane's charge is no reading, so each charge is
/// counted once and the spends add up to the balance's drop; credits
/// added, a rise past the last hour's charges, are taken; a restart
/// goes on from the lowest balance with the day's spends.
#[test]
fn a_stale_balance_from_a_concurrent_reply_counts_no_charge_twice() {
    let w = world("codex-wallet-stale");
    let now = 1_795_900_000;
    let other = w.rollout.with_file_name("rollout-2026-11-24T10-00-00-00000000-0000-7000-8000-000000000002.jsonl");
    std::fs::write(&other, "{\"type\":\"session_meta\",\"payload\":{\"cwd\":\"/w/b\"}}\n").unwrap();
    let start = now - H;
    let two = |now: i64| Snapshot { now, feed_at: Some(now), accounts: accounts(now), panes: vec![pane(&w.rollout, start), PaneIn { sid: 488, ..pane(&other, start) }] };
    let mut a = CodexAlloc::new(w.dir.clone());
    a.observe(&two(now - 600));
    append(&w.rollout, &[reading(now - 500, 100.0, r#""100.0""#)]);
    append(&other, &[reading(now - 490, 100.0, r#""98.0""#)]);
    a.observe(&two(now - 480));
    // the first pane's next reply left before the other's charge; its next one after
    append(&w.rollout, &[reading(now - 470, 100.0, r#""99.0""#), reading(now - 450, 100.0, r#""97.0""#)]);
    a.observe(&two(now - 440));
    assert_eq!(amounts(&w.dir, "spend"), ["amount=2.000000", "amount=1.000000"], "the stale 99 is no reading");

    // credits added: far more than the last hour's charges
    append(&other, &[reading(now - 400, 100.0, r#""597.0""#), reading(now - 390, 100.0, r#""596.0""#)]);
    a.observe(&two(now - 380));
    assert_eq!(amounts(&w.dir, "spend"), ["amount=2.000000", "amount=1.000000", "amount=1.000000"]);
    assert!(rows(&w.dir, "wallet_drop").is_empty());

    // a restart takes the lowest balance and the day's spends back
    let mut again = CodexAlloc::new(w.dir.clone());
    again.observe(&two(now - 300));
    append(&w.rollout, &[reading(now - 200, 100.0, r#""596.5""#), reading(now - 100, 100.0, r#""595.0""#)]);
    again.observe(&two(now));
    assert_eq!(amounts(&w.dir, "spend").last().map(String::as_str), Some("amount=1.000000"), "counted from 596, the stale 596.5 is no reading");
    assert_eq!(rows(&w.dir, "spend").len(), 4);
    let (_, view) = wallets::all("codex").into_iter().find(|(p, _)| *p == 2).expect("published");
    assert_eq!(view.balance, 595.0);
    assert!((view.spent_24h - 5.0).abs() < 1e-9, "{view:?}");
}

/// A second pane, 488, on the same account; the snapshot of both.
fn two_panes(w: &super::alloc_tests::World, n: u8, start: i64) -> (std::path::PathBuf, impl Fn(i64) -> Snapshot) {
    let other = w.rollout.with_file_name(format!("rollout-2026-11-24T10-00-00-00000000-0000-7000-8000-00000000000{n}.jsonl"));
    std::fs::write(&other, "{\"type\":\"session_meta\",\"payload\":{\"cwd\":\"/w/b\"}}\n").unwrap();
    let (a, b) = (w.rollout.clone(), other.clone());
    let two = move |now: i64| Snapshot { now, feed_at: Some(now), accounts: accounts(now), panes: vec![pane(&a, start), PaneIn { sid: 488, ..pane(&b, start) }] };
    (other, two)
}

/// One credit added while the last hour spent two: the pane that read
/// higher before it reads it as stale; the pane whose previous reading
/// was the lowest reads above that, and the rise is taken at once.
#[test]
fn a_small_top_up_is_taken_from_the_pane_that_read_lower_before_it() {
    let w = world("codex-wallet-topup");
    let now = 1_795_900_000;
    let (other, two) = two_panes(&w, 2, now - H);
    let mut a = CodexAlloc::new(w.dir.clone());
    a.observe(&two(now - 600));
    append(&w.rollout, &[reading(now - 500, 100.0, r#""100.0""#)]);
    append(&other, &[reading(now - 490, 100.0, r#""98.0""#)]);
    a.observe(&two(now - 480));
    append(&w.rollout, &[reading(now - 470, 100.0, r#""99.0""#)]);
    append(&other, &[reading(now - 460, 100.0, r#""98.8""#)]);
    append(&w.rollout, &[reading(now - 450, 100.0, r#""98.5""#)]);
    a.observe(&two(now - 440));
    assert_eq!(amounts(&w.dir, "spend"), ["amount=2.000000", "amount=0.300000"], "98.8 taken, 98.5 spent from it");
}

/// Credits added that are fewer than the last hour's spending, read
/// first by a pane with no reading before: no fact while the spend is in
/// the window, and what was spent from them meanwhile makes none; once
/// the window is past the spend, the rise is taken.
#[test]
fn a_small_top_up_read_by_a_new_pane_is_swallowed_until_the_window_passes() {
    let w = world("codex-wallet-topup-late");
    let now = 1_795_900_000;
    let (other, two) = two_panes(&w, 3, now - 2 * H);
    let mut a = CodexAlloc::new(w.dir.clone());
    a.observe(&two(now - 6000));
    append(&w.rollout, &[reading(now - 5000, 100.0, r#""100.0""#), reading(now - 4900, 100.0, r#""95.0""#)]);
    a.observe(&two(now - 4890));
    // three credits added; the other pane's first reading and its next
    append(&other, &[reading(now - 4800, 100.0, r#""97.9""#), reading(now - 4700, 100.0, r#""97.5""#)]);
    a.observe(&two(now - 4690));
    assert_eq!(amounts(&w.dir, "spend"), ["amount=5.000000"], "within the hour after the spend, the rise reads stale");
    append(&other, &[reading(now - 1000, 100.0, r#""97.0""#), reading(now - 900, 100.0, r#""96.0""#)]);
    a.observe(&two(now - 890));
    assert_eq!(amounts(&w.dir, "spend"), ["amount=5.000000", "amount=1.000000"], "past the hour, 97 is taken");
    let (_, view) = wallets::all("codex").into_iter().find(|(p, _)| *p == 2).expect("published");
    assert_eq!(view.balance, 96.0);
}

/// A restart reads the balance back from the newest fact; when a day
/// from then on dropped spend facts, the balance is older than they
/// are, so the first reading after the restart makes no fact.  A day
/// that dropped them before the newest fact leaves the balance as read.
#[test]
fn a_restart_after_a_day_that_dropped_spends_reads_the_balance_afresh() {
    use crate::plugins::claudecode::allocation_events::{DAY, ymd};
    let w = world("codex-wallet-short-day");
    let now = 1_795_900_000;
    let marker = |at: i64| {
        let line = format!("{at}\tcodex\t0\tdropped\t-\t-\tkind=spend lines=0000000003 bytes=000000000300\n");
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(w.dir.join(format!("{}.tsv", ymd(at)))).unwrap();
        std::io::Write::write_all(&mut f, line.as_bytes()).unwrap();
    };
    let mut a = CodexAlloc::new(w.dir.clone());
    a.observe(&snap(&w.rollout, now - 600, now - H));
    append(&w.rollout, &[reading(now - 500, 100.0, r#""100.0""#), reading(now - 490, 100.0, r#""98.0""#)]);
    a.observe(&snap(&w.rollout, now - 480, now - H));
    marker(now - DAY);
    let mut again = CodexAlloc::new(w.dir.clone());
    again.observe(&snap(&w.rollout, now - 450, now - H));
    append(&w.rollout, &[reading(now - 440, 100.0, r#""97.0""#)]);
    again.observe(&snap(&w.rollout, now - 435, now - H));
    assert_eq!(amounts(&w.dir, "spend"), ["amount=2.000000", "amount=1.000000"], "the day before dropped spends older than the newest fact");

    // spends dropped today: the real balance fell to 90 unwritten
    marker(now - 430);
    let mut third = CodexAlloc::new(w.dir.clone());
    third.observe(&snap(&w.rollout, now - 300, now - H));
    append(&w.rollout, &[reading(now - 200, 100.0, r#""90.0""#), reading(now - 100, 100.0, r#""89.0""#)]);
    third.observe(&snap(&w.rollout, now, now - H));
    assert_eq!(amounts(&w.dir, "spend"), ["amount=2.000000", "amount=1.000000", "amount=1.000000"], "90 is only a balance, 89 a spend");
}
