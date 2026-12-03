//! One login at two numbers is one account with one allowance: the
//! panes on both count on it, and neither is moved for the duplication.

use marspot_term::id_hash::IdMap;
use super::*;
use crate::plugins::claudecode::allocation_adapter::{Allocation, events_dir};
use crate::plugins::claudecode::allocation_inputs::snapshot;

/// 2026-11-05 00:00 UTC, when the feed below was written.
const FED: i64 = 1_793_836_800;

fn log_in(home: &Path, n: u8, mail: &str) {
    fs::create_dir_all(home.join(format!(".claude-profile-{n}/sessions"))).unwrap();
    fs::write(home.join(format!(".claude-profile-{n}/.claude.json")), format!("{{\n  \"oauthAccount\": {{\n    \"emailAddress\": \"{mail}\"\n  }}\n}}")).unwrap();
}

/// P3 and P7 logged in to one account with 70% of its week left; P1 and
/// P2 of the home are not in the feed.
fn feed(home: &Path) {
    let renews = FED + 150 * 3600;
    fs::write(
        usage_feed(home),
        format!(
            r#"{{"generated_at": "2026-11-05T00:00:00+00:00", "accounts": [
               {{"name":"C","email":"dup3@example","status":"allowed","utilization_5h":null,
                "utilization_7d":0.30,"reset_5h":null,"reset_7d":{renews},"tier":"default_claude_max_20x",
                "collected_at":"2026-11-05T00:00:00+00:00",
                "model_limits":[{{"label":"Fable","utilization":0.0,"reset":{renews}}}]}}]}}"#
        ),
    )
    .unwrap();
}

#[test]
fn rebalance_one_login_at_two_numbers_is_one_account_and_moves_no_pane() {
    let home = quota_home("dup");
    log_in(&home, 3, "dup3@example");
    log_in(&home, 7, "dup3@example");
    feed(&home);
    let host = FakeHost::new(home.join("state"));
    let on = |n: u8, uuid: &str| {
        let mut m = pane_on_p1(&home, uuid);
        m.profile_num = n;
        m.config_dir = Some(home.join(format!(".claude-profile-{n}")).to_string_lossy().into_owned());
        m
    };
    let mut plugin = stranded_plugin(on(3, "u-81"), 81);
    plugin.last_meta.insert(80, on(7, "u-80"));
    plugin.host_load = || None;
    for sid in [80, 81] {
        let resting = crate::plugins::PaneStatusView { status: marspot_agent::state::PaneStatus::AwaitingUser, held: Duration::from_secs(600), quiescent: true };
        host.status.lock().unwrap().insert(sid, resting);
    }
    let mut result = scan_of(81, CcActivity::AwaitingUser);
    result.sessions_seen.push(80);
    result.new_activity.insert(80, CcActivity::AwaitingUser);
    result.new_vetoes.insert(80, (false, false));
    result.new_models.insert(80, "opus-5-5".into());
    for (s, m) in &plugin.last_meta {
        result.new_meta.insert(*s, m.clone());
    }
    (result.usage, result.choices) = quota_inputs(&result.new_meta);
    let mut alloc = Allocation::new(events_dir(&marspot::paths::state_root()));
    let none = IdMap::default();
    alloc.observe(&snapshot(&result, &HashMap::new(), &none, FED - 9000));
    alloc.observe(&snapshot(&result, &HashMap::new(), &none, FED + 60));
    let view = alloc.view.take().expect("a plan");
    // one account, its room counted once, carrying the panes of both numbers
    let ids: Vec<u8> = view.accounts.iter().map(|q| q.id).collect();
    assert_eq!(ids, [3], "{:?}", view.accounts);
    assert!((view.accounts[0].r - 0.7).abs() < 0.02, "{:?}", view.accounts[0]);
    let mut on_it: Vec<(u64, u8)> = view.panes.iter().map(|r| (r.0, r.1)).collect();
    marspot_sort::all(&mut on_it);
    assert_eq!(on_it, [(80, 3), (81, 3)]);
    assert!(view.rest.is_empty(), "no move for the duplication: {:?}", view.rest.keys().collect::<Vec<_>>());
    result.alloc = Some(view);
    marspot::settings::set_for_test(marspot::settings::Settings { cc_rebalance: marspot::settings::Rebalance::Live, ..Default::default() });
    plugin.sweep_unusable_profiles(&host, &result);
    plugin.sweep_unusable_profiles(&host, &result);
    assert!(host.submitted.lock().unwrap().is_empty(), "{:?}", host.logged.lock().unwrap());
}
