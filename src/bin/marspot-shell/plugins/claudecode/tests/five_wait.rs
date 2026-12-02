//! A pane its account's five-hour window alone shuts out waits there,
//! and hears that the window renewed only on the account it waited on.
//! A helper never waits: it moves.

use super::super::switching::refused_choice::FIVE_WAITS;
use super::*;

const SID: u64 = 81;

fn now_s() -> i64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs() as i64
}

/// P1 with its five hours at `five` (renewing in two minutes) and its
/// week at `week`; P2 with room and no window.
fn feed(home: &std::path::Path, tag: &str, status: &str, five: f64, week: f64) {
    let renews = now_s() + 120;
    fs::write(
        usage_feed(home),
        format!(
            r#"{{"generated_at": "2026-11-06T00:00:00+00:00", "accounts": [
               {{"name":"A","email":"{tag}1@example","status":"{status}","utilization_5h":{five},
                "utilization_7d":{week},"reset_5h":{renews},"reset_7d":4102444800,"tier":"default_claude_max_20x"}},
               {{"name":"B","email":"{tag}2@example","status":"allowed","utilization_5h":null,
                "utilization_7d":0.2,"reset_5h":null,"reset_7d":4103049600,"tier":"default_claude_max_20x"}}]}}"#
        ),
    )
    .unwrap();
}

fn on(home: &std::path::Path, profile: u8) -> BindMeta {
    let mut m = pane_on_p1(home, "u-81");
    m.profile_num = profile;
    m.config_dir = Some(home.join(format!(".claude-profile-{profile}")).to_string_lossy().into_owned());
    m
}

fn renewed(host: &FakeHost) -> Vec<String> {
    host.logged.lock().unwrap().iter().filter(|(e, _)| e == "quota.five.renewed").map(|(_, l)| l.clone()).collect()
}

/// P1 shut by its five hours alone, the pane refused on it; settings for
/// this test's thread only, so tests on other threads read their own.
fn shut(tag: &str) -> (TestHome, FakeHost, ClaudecodePlugin, ScanResult) {
    marspot::settings::set_for_thread(marspot::settings::Settings { cc_rebalance: marspot::settings::Rebalance::Off, ..Default::default() });
    let home = quota_home(tag);
    feed(&home, tag, "rejected", 0.99, 0.4);
    let host = FakeHost::new(home.join("state"));
    let plugin = stranded_plugin(on(&home, 1), SID);
    let result = scan_of(SID, CcActivity::AwaitingUser);
    (home, host, plugin, result)
}

/// Waiting on P1 for its window: no move; P1 answering again tells it so.
fn waiting(tag: &str) -> (TestHome, FakeHost, ClaudecodePlugin, ScanResult) {
    let (home, host, mut plugin, mut result) = shut(tag);
    sweep_after_notice(&mut plugin, &host, &mut result);
    assert_eq!(plugin.stranded.get(&SID).and_then(|s| s.hold_said), Some(FIVE_WAITS));
    assert!(host.submitted.lock().unwrap().is_empty(), "it waits on P1");
    (home, host, plugin, result)
}

#[test]
fn a_pane_that_waited_for_the_five_hours_hears_they_renewed() {
    let (home, host, mut plugin, mut result) = waiting("fw");
    feed(&home, "fw", "allowed", 0.0, 0.4);
    sweep(&mut plugin, &host, &mut result);
    assert!(plugin.stranded.is_empty(), "P1 answers it again");
    let said = renewed(&host);
    assert_eq!(said.len(), 1, "{said:?}");
    assert!(said[0].contains("P1"), "{said:?}");
}

#[test]
fn a_wait_that_turns_into_a_move_says_nothing_of_the_window_on_the_new_account() {
    let (home, host, mut plugin, mut result) = waiting("fm");
    // its week runs out as well: the window is no longer the reason
    feed(&home, "fm", "rejected", 0.99, 1.0);
    sweep_after_notice(&mut plugin, &host, &mut result);
    let handed = host.submitted.lock().unwrap().clone();
    assert_eq!(handed.len(), 1, "it moves: {handed:?}");
    assert_eq!(plugin.stranded.get(&SID).and_then(|s| s.hold_said), None, "the wait is over");
    // bound on P2 now, which answers it
    plugin.last_meta.insert(SID, on(&home, 2));
    sweep(&mut plugin, &host, &mut result);
    assert!(plugin.stranded.is_empty());
    assert!(renewed(&host).is_empty(), "P2 had no window to renew: {:?}", renewed(&host));
}

#[test]
fn a_helper_its_five_hours_shut_out_moves_rather_than_waits() {
    let (_home, host, mut plugin, mut result) = shut("fh");
    result.helpers = super::super::with_helpers::HelperRoles::of([(50, 0), (SID, 50)]);
    sweep_after_notice(&mut plugin, &host, &mut result);
    assert_ne!(plugin.stranded.get(&SID).and_then(|s| s.hold_said), Some(FIVE_WAITS), "a helper does not wait");
    let handed = host.submitted.lock().unwrap().clone();
    assert_eq!(handed.len(), 1, "it moves: {handed:?}");
    assert!(host.sent.lock().unwrap().iter().any(|(s, t)| *s == SID && t.contains(".claude-profile-2")), "to P2");
}

#[test]
fn settings_set_for_this_thread_are_not_read_on_another() {
    let off = marspot::settings::Settings { cc_rebalance: marspot::settings::Rebalance::Off, ..Default::default() };
    let live = marspot::settings::Settings { cc_rebalance: marspot::settings::Rebalance::Live, ..Default::default() };
    marspot::settings::set_for_thread(off);
    let other = std::thread::spawn(move || {
        marspot::settings::set_for_thread(live);
        marspot::settings::get().cc_rebalance
    });
    assert_eq!(other.join().unwrap(), marspot::settings::Rebalance::Live);
    assert_eq!(marspot::settings::get().cc_rebalance, marspot::settings::Rebalance::Off);
}
