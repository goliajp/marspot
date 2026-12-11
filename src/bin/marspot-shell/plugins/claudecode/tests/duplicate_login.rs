//! One login at two numbers is one account with one allowance: the
//! panes on both count on it, and neither is moved for the duplication;
//! a pane on the second number leaves the account when it runs short,
//! told of the number it is really on.

use marspot_term::id_hash::IdMap;
use super::*;
use crate::plugins::claudecode::allocation_adapter::{Allocation, events_dir};
use crate::plugins::claudecode::allocation_exec::Order;
use crate::plugins::claudecode::allocation_inputs::snapshot;

/// 2026-11-05 00:00 UTC, when the feed below was written.
const FED: i64 = 1_793_836_800;

fn log_in(home: &Path, n: u8, mail: &str) {
    fs::create_dir_all(home.join(format!(".claude-profile-{n}/sessions"))).unwrap();
    fs::write(home.join(format!(".claude-profile-{n}/.claude.json")), format!("{{\n  \"oauthAccount\": {{\n    \"emailAddress\": \"{mail}\"\n  }}\n}}")).unwrap();
    store_login(home, n);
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

/// P3 and P7 logged in to one account with 3% of its week left, P5 to
/// one nearly unused, as of now.
fn short_feed(home: &Path) {
    let now = crate::plugins::claudecode::rooms::unix_now();
    let (at, renews) = (crate::plugins::usage::iso_utc(now), now + 100 * 3600);
    let row = |mail: &str, week: f64| {
        format!(
            r#"{{"name":"{mail}","email":"{mail}","status":"allowed","utilization_5h":null,"utilization_7d":{week},
                "reset_5h":null,"reset_7d":{renews},"tier":"default_claude_max_20x","collected_at":"{at}",
                "model_limits":[{{"label":"Fable","utilization":0.0,"reset":{renews}}}]}}"#
        )
    };
    let text = format!(r#"{{"generated_at":"{at}","accounts":[{},{}]}}"#, row("dup3@example", 0.97), row("dup5@example", 0.10));
    fs::write(usage_feed(home), text).unwrap();
}

/// Pane 80 resting on P7, the second number of the short account, and
/// the scan as the worker hands it over with the plan's own moves left
/// out.
fn on_second_number() -> (TestHome, FakeHost, ClaudecodePlugin, ScanResult) {
    let home = quota_home("dupleave");
    for (n, mail) in [(3, "dup3@example"), (7, "dup3@example"), (5, "dup5@example")] {
        log_in(&home, n, mail);
    }
    short_feed(&home);
    let host = FakeHost::new(home.join("state"));
    let mut meta = pane_on_p1(&home, "u-80");
    meta.profile_num = 7;
    meta.config_dir = Some(home.join(".claude-profile-7").to_string_lossy().into_owned());
    let mut plugin = stranded_plugin(meta, 80);
    plugin.host_load = || None;
    let resting = crate::plugins::PaneStatusView { status: marspot_agent::state::PaneStatus::AwaitingUser, held: Duration::from_secs(600), quiescent: true };
    host.status.lock().unwrap().insert(80, resting);
    let mut result = scan_of(80, CcActivity::AwaitingUser);
    for (s, m) in &plugin.last_meta {
        result.new_meta.insert(*s, m.clone());
    }
    (result.usage, result.choices) = quota_inputs(&result.new_meta);
    let mut alloc = Allocation::new(events_dir(&marspot::paths::state_root()));
    let now = crate::plugins::claudecode::rooms::unix_now();
    alloc.observe(&snapshot(&result, &HashMap::new(), &IdMap::default(), now));
    let mut view = alloc.view.take().expect("a plan");
    assert_eq!(view.panes.iter().map(|r| (r.0, r.1)).collect::<Vec<_>>(), [(80, 3)], "the planner names the account by P3");
    view.rest.clear();
    view.spread.clear();
    result.alloc = Some(view);
    (home, host, plugin, result)
}

fn lines(host: &FakeHost, tag: &str) -> Vec<String> {
    host.logged.lock().unwrap().iter().filter(|(e, _)| e == tag).map(|(_, l)| l.clone()).collect()
}

/// The planner's executor, live at C, watching pane 80's switch from the
/// account P3 to P5 over the worker's snapshot of `result`: it tells the
/// pane at `now`, the inbox takes the notice, and a minute later it
/// orders the switch.  The orders and what it logged.
fn executor_orders(result: &ScanResult, now: i64) -> (Vec<Order>, Vec<(&'static str, String)>) {
    use crate::plugins::claudecode::allocation_exec::{Exec, Person, Scan, Watch};
    use crate::plugins::claudecode::worker_loop::holds;
    use marspot_agent::sched::level2::Limits;
    use marspot_agent::sched::level2::exec::{NOTICE_S, Watched};
    use marspot_agent::sched::level2::ladder::{Ladder, Step};
    let state = marspot::paths::state_root();
    let mut a = Allocation::new(events_dir(&state));
    let mut x = Exec::load(&state, now);
    x.ladder = Ladder { step: Step::C, ..Ladder::default() };
    let w = Watched { open_at: now, dead_at: now + 4 * 3600, exempt: false, clean_per_h: 0.09, long_background: false, lost_work: 0.0, gain: 0.01, noticed_at: None };
    let watches = [Watch { sid: 80, from: 3, to: 5, w }];
    let sc = Scan { watches: &watches, lim: &Limits::BALANCED, unforeseen: 0, refused: &[], waits: &[], setting_live: true, person: Person::default(), full: 0 };
    let held = holds(result, None);
    let at = |t: i64| snapshot(result, &HashMap::new(), &IdMap::default(), t);
    let mut log = Vec::new();
    assert!(x.step(&mut a, &at(now), &held, &sc, &mut log).is_empty(), "the notice comes first: {log:?}");
    x.deliver_all();
    let orders = x.step(&mut a, &at(now + NOTICE_S), &held, &sc, &mut log);
    (orders, log)
}

#[test]
fn rebalance_a_pane_on_the_second_number_leaves_the_short_account_by_the_plan_s_order() {
    use crate::plugins::claudecode::allocation_exec::say::SAID;
    let (_home, host, mut plugin, mut result) = on_second_number();
    SAID.with(|s| s.borrow_mut().clear());
    let now = crate::plugins::claudecode::rooms::unix_now();
    let (orders, log) = executor_orders(&result, now);
    assert_eq!(orders, [Order { sid: 80, from: 3, to: 5, noticed_at: Some(now), exempt: false }], "{log:?}");
    let said = SAID.with(|s| s.borrow().clone());
    assert!(said.len() == 1 && (said[0].0, said[0].1) == (80, 7) && said[0].2.contains("从账号 P7 切换到 P5"), "{said:?}");
    let ordered: Vec<&String> = log.iter().filter(|(t, _)| *t == "sched.switch.order").map(|(_, l)| l).collect();
    assert!(ordered.len() == 1 && ordered[0].starts_with("sid=80 P7 → P5 account=P3 "), "{log:?}");
    result.plan_orders = orders;
    marspot::settings::set_for_test(marspot::settings::Settings { cc_rebalance: marspot::settings::Rebalance::Live, ..Default::default() });
    plugin.sweep_unusable_profiles(&host, &result);
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "{:?}", host.logged.lock().unwrap());
    assert!(host.sent.lock().unwrap()[0].1.contains(".claude-profile-5"));
    assert_eq!(lines(&host, "sched.switch.done"), ["sid=80 P7 → P5 account=P3 timed"]);
}

#[test]
fn rebalance_a_pane_on_the_second_number_is_told_its_own_number_and_leaves_by_the_value_spread() {
    use crate::plugins::claudecode::allocation_exec::say::SAID;
    let (_home, host, mut plugin, mut result) = on_second_number();
    let mut s = marspot::settings::Settings { cc_rebalance: marspot::settings::Rebalance::Live, ..Default::default() };
    s.sched.value_moves = marspot::settings::AgentAllocation::Live;
    marspot::settings::set_for_test(s);
    let need = marspot_agent::sched::drive::spread::Need::Fable;
    let j = marspot_agent::sched::level2::objective::J::default();
    let v = marspot_agent::sched::level2::value::Valued { sid: 80, from: 3, to: 5, need, before: j, after: j, switch: 0.001, value: 0.003 };
    result.alloc.as_mut().unwrap().spread = vec![v];
    SAID.with(|s| s.borrow_mut().clear());
    plugin.sweep_unusable_profiles(&host, &result);
    let told = lines(&host, "quota.spread_told");
    assert!(told.len() == 1 && told[0].starts_with("sid=80 P7 → P5 "), "{told:?} {:?}", host.logged.lock().unwrap());
    let said = SAID.with(|s| s.borrow().clone());
    assert!(said.len() == 1 && (said[0].0, said[0].1) == (80, 7) && said[0].2.contains("从账号 P7 切换到 P5"), "{said:?}");
    // the notice's minute passes
    plugin.leave.spread_told.as_mut().expect("a move is noticed").2 = Instant::now().checked_sub(Duration::from_secs(61)).unwrap();
    plugin.sweep_unusable_profiles(&host, &result);
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "{:?}", host.logged.lock().unwrap());
    assert!(host.sent.lock().unwrap()[0].1.contains(".claude-profile-5"));
    assert!(lines(&host, "quota.spreading").iter().any(|l| l.starts_with("sid=80 P7 → P5 ")));
}
