//! A login the usage endpoint refused once, from the reading to the
//! panes: five on the account, two of them mid-turn.

use super::leaving::{moved, panes_on, rebalance_mode};
use super::*;
use crate::plugins::usage::auth_replay::Passes;

const PANES: [(u64, f64, bool); 5] = [(301, 100.0, false), (302, 100.0, true), (303, 100.0, false), (304, 100.0, true), (305, 100.0, false)];

/// P1 read ten minutes ago with most of its week left, P2 as well, and
/// the five panes on P1 left where they are.
fn read_and_resting(tag: &str) -> (TestHome, FakeHost, ClaudecodePlugin, ScanResult, Passes, i64) {
    rebalance_mode(marspot::settings::Rebalance::Off);
    let home = quota_home(tag);
    let now = rooms::unix_now();
    let mut usage = Passes::new(&home, &home.join("stand-ins"), &usage_feed(&home));
    usage.login(1, "tok-1", now + 600);
    usage.login(2, "tok-2", now + 20_000);
    usage.answer("tok-1", 16, 9, 30, now);
    usage.answer("tok-2", 20, 10, 5, now);
    usage.pass(now - 600, |_| {});
    let host = FakeHost::new(home.join("state"));
    let (mut plugin, mut result) = panes_on(&home, tag, &host, 1, &PANES);
    sweep_after_notice(&mut plugin, &host, &mut result);
    assert_left_alone(&host);
    (home, host, plugin, result, usage, now)
}

fn assert_left_alone(host: &FakeHost) {
    let said: Vec<_> = host.logged.lock().unwrap().iter().filter(|(e, _)| e == "quota.stranded" || e.starts_with("quota.moving")).cloned().collect();
    assert_eq!((moved(host), said), (vec![], vec![]), "no pane is told or moved");
}

#[test]
fn one_refused_reading_between_two_good_ones_moves_no_pane() {
    let (_home, host, mut plugin, mut result, mut usage, now) = read_and_resting("ab");

    // the CLI renews the token in the moment the reading is taken
    usage.refuse("tok-1", 401);
    usage.pass(now - 300, |u| {
        u.login(1, "tok-1b", now + 28_800);
        u.answer("tok-1b", 16, 9, 30, now);
    });
    sweep_after_notice(&mut plugin, &host, &mut result);
    sweep_after_notice(&mut plugin, &host, &mut result);
    assert_left_alone(&host);

    usage.login(1, "tok-1b", now + 28_800);
    usage.answer("tok-1b", 16, 9, 30, now);
    usage.pass(now, |_| {});
    sweep_after_notice(&mut plugin, &host, &mut result);
    assert_left_alone(&host);
}

/// The second look says nothing either way: the account is in doubt
/// until the next reading, and nothing leaves it meanwhile.
#[test]
fn an_account_in_doubt_keeps_its_panes() {
    let (home, host, mut plugin, mut result, mut usage, now) = read_and_resting("ad");
    usage.refuse("tok-1", 401);
    usage.pass(now - 300, |_| std::fs::remove_file(home.join("stand-ins/answer-tok-1")).unwrap());
    sweep_after_notice(&mut plugin, &host, &mut result);
    sweep_after_notice(&mut plugin, &host, &mut result);
    assert_left_alone(&host);
}

/// The login is removed between the two looks: the next reading finds
/// it gone, and the panes leave.
#[test]
fn a_login_refused_and_then_removed_moves_every_pane_after_the_next_reading() {
    let (_home, host, mut plugin, mut result, mut usage, now) = read_and_resting("ar");
    usage.refuse("tok-1", 401);
    usage.pass(now - 300, |u| u.logout(1));
    sweep_after_notice(&mut plugin, &host, &mut result);
    assert_left_alone(&host);
    usage.pass(now, |_| {});
    sweep_after_notice(&mut plugin, &host, &mut result);
    assert_eq!(moved(&host), PANES.map(|p| p.0), "{:?}", host.logged.lock().unwrap());
}

/// Within one notice of the reading that found it, as before.
#[test]
fn a_login_refused_twice_moves_every_pane_after_the_notice() {
    let (_home, host, mut plugin, mut result, mut usage, now) = read_and_resting("ao");
    usage.refuse("tok-1", 401);
    usage.pass(now, |_| {});
    sweep(&mut plugin, &host, &mut result);
    assert_eq!(moved(&host), Vec::<u64>::new(), "told first");
    let told = host.logged.lock().unwrap().iter().filter(|(e, _)| e == "quota.moving.told").count();
    assert_eq!(told, PANES.len());
    pass_notice(&mut plugin);
    sweep(&mut plugin, &host, &mut result);
    assert_eq!(moved(&host), PANES.map(|p| p.0), "{:?}", host.logged.lock().unwrap());
    assert!(host.sent.lock().unwrap().iter().all(|(_, s)| s.contains(".claude-profile-2")));
}

/// P1 uses an API key: no login was ever stored for it, and every
/// reading finds none.
#[test]
fn an_account_that_never_had_a_stored_login_keeps_its_panes() {
    rebalance_mode(marspot::settings::Rebalance::Off);
    let home = quota_home("an");
    let now = rooms::unix_now();
    let mut usage = Passes::new(&home, &home.join("stand-ins"), &usage_feed(&home));
    usage.login(2, "tok-2", now + 20_000);
    usage.answer("tok-2", 20, 10, 5, now);
    let host = FakeHost::new(home.join("state"));
    let (mut plugin, mut result) = panes_on(&home, "an", &host, 1, &PANES);
    for ago in [900, 600, 300, 0] {
        usage.pass(now - ago, |_| {});
        sweep_after_notice(&mut plugin, &host, &mut result);
        assert_left_alone(&host);
    }
}
