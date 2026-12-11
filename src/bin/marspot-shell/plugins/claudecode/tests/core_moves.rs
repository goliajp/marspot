//! A resting pane moved by the allocation's objective: written down
//! with everything that chose it under `dryrun`, moved under `live`.

use marspot_term::id_hash::IdMap;
use super::*;
use crate::plugins::allocation::replay::replay;
use crate::plugins::claudecode::allocation_adapter::{Allocation, events_dir};
use crate::plugins::claudecode::allocation_inputs::snapshot;

/// 2026-11-05 00:00 UTC, when the feed below was written.
const FED: i64 = 1_793_836_800;

/// The busy pane on P2.
const BESIDE: u64 = 80;

/// P1 renews in 150 hours with 90% of its week left and nobody on it;
/// P2, where the pane is, renews in 30 with 10% left, which the pane and
/// a busy one beside it use up in under eight hours.  The busy one, the
/// lower numbered of the two, stays to use up P2; on P1 all the resting
/// one uses would lapse.
fn feed(home: &Path) {
    let renews = FED + 150 * 3600;
    let renews2 = FED + 30 * 3600;
    fs::write(
        usage_feed(home),
        format!(
            r#"{{"generated_at": "2026-11-05T00:00:00+00:00", "accounts": [
               {{"name":"A","email":"plan1@example","status":"allowed","utilization_5h":null,
                "utilization_7d":0.10,"reset_5h":null,"reset_7d":{renews},"tier":"default_claude_max_20x",
                "collected_at":"2026-11-05T00:00:00+00:00",
                "model_limits":[{{"label":"Fable","utilization":0.0,"reset":{renews}}}]}},
               {{"name":"B","email":"plan2@example","status":"allowed","utilization_5h":null,
                "utilization_7d":0.90,"reset_5h":null,"reset_7d":{renews2},"tier":"default_claude_max_20x",
                "collected_at":"2026-11-05T00:00:00+00:00",
                "model_limits":[{{"label":"Fable","utilization":0.0,"reset":{renews2}}}]}}]}}"#
        ),
    )
    .unwrap();
}

/// The scan as the worker hands it over: the bindings, the feed, and
/// the allocation's view, the pane watched two and a half hours first so
/// it is past the cooldown that follows a binding.
fn scan(plugin: &ClaudecodePlugin, sid: u64, alloc: &mut Allocation) -> ScanResult {
    let mut result = scan_of(sid, CcActivity::AwaitingUser);
    result.sessions_seen.push(BESIDE);
    result.new_activity.insert(BESIDE, CcActivity::Working);
    result.new_vetoes.insert(BESIDE, (true, false));
    result.new_models.insert(BESIDE, "opus-5-5".into());
    for (s, m) in &plugin.last_meta {
        result.new_meta.insert(*s, m.clone());
    }
    (result.usage, result.choices) = quota_inputs(&result.new_meta);
    let none = IdMap::default();
    alloc.observe(&snapshot(&result, &HashMap::new(), &none, FED - 9000));
    alloc.observe(&snapshot(&result, &HashMap::new(), &none, FED + 60));
    result.alloc = alloc.view.take();
    result
}

#[test]
fn rebalance_dryrun_writes_the_plan_move_with_its_inputs_and_live_moves() {
    let home = quota_home("plan");
    feed(&home);
    let host = FakeHost::new(home.join("state"));
    let sid = 81u64;
    let mut on_p2 = pane_on_p1(&home, "u-81");
    on_p2.profile_num = 2;
    on_p2.config_dir = Some(home.join(".claude-profile-2").to_string_lossy().into_owned());
    let mut plugin = stranded_plugin(on_p2.clone(), sid);
    let mut beside = on_p2;
    beside.uuid = "u-80".into();
    plugin.last_meta.insert(BESIDE, beside);
    // the machine's load holds a resting move; this one is not about it
    plugin.host_load = || None;
    host.status.lock().unwrap().insert(
        sid,
        crate::plugins::PaneStatusView { status: marspot_agent::state::PaneStatus::AwaitingUser, held: Duration::from_secs(600), quiescent: true },
    );
    let mut alloc = Allocation::new(events_dir(&marspot::paths::state_root()));
    let result = scan(&plugin, sid, &mut alloc);
    let (to, why, _) = result.alloc.as_ref().unwrap().rest.get(&sid).cloned().expect("the objective moves it");
    assert_eq!((to, why.word()), (1, "lapse-boundary"));
    let mode = |m| marspot::settings::set_for_test(marspot::settings::Settings { cc_rebalance: m, ..Default::default() });

    mode(marspot::settings::Rebalance::DryRun);
    plugin.sweep_unusable_profiles(&host, &result);
    assert!(host.submitted.lock().unwrap().is_empty(), "dryrun moves nothing");
    let would: Vec<String> = host.logged.lock().unwrap().iter().filter(|(e, _)| e == "rebalance.would_move").map(|(_, l)| l.clone()).collect();
    assert_eq!(would.len(), 1, "{:?}", host.logged.lock().unwrap());
    // the line carries every input: fed back, the same decision comes out
    let inputs = would[0].split_once(") ").unwrap().1;
    assert_eq!(replay(inputs).unwrap().map(|(t, w)| (t, w.word())), Some((1, "lapse-boundary")), "{}", would[0]);
    plugin.sweep_unusable_profiles(&host, &result);
    assert_eq!(host.logged.lock().unwrap().iter().filter(|(e, _)| e == "rebalance.would_move").count(), 1, "said once");

    mode(marspot::settings::Rebalance::Off);
    plugin.sweep_unusable_profiles(&host, &result);
    assert!(host.submitted.lock().unwrap().is_empty());

    mode(marspot::settings::Rebalance::Live);
    plugin.focused_sid = Some(sid);
    plugin.sweep_unusable_profiles(&host, &result);
    assert!(host.submitted.lock().unwrap().is_empty(), "not under the user's cursor");
    plugin.focused_sid = None;

    plugin.sweep_unusable_profiles(&host, &result);
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "moved");
    let sent = host.sent.lock().unwrap().clone();
    assert!(sent[0].1.contains(".claude-profile-1"), "to P1: {:?}", sent[0].1);
    assert!(sent[0].1.contains("--model 'claude-opus-5-5'"), "on the model it was on: {:?}", sent[0].1);
    assert!(!sent[0].1.contains(&resume_word()), "nothing to carry on with: {:?}", sent[0].1);
    assert_eq!(plugin.rebalanced.get(&sid).map(|(_, to)| *to), Some(1));
    // the move is a fact with what chose it
    let dir = events_dir(&marspot::paths::state_root());
    let text: String = fs::read_dir(&dir).unwrap().map(|e| fs::read_to_string(e.unwrap().path()).unwrap()).collect();
    let moved: Vec<&str> = text.lines().filter(|l| l.split('\t').nth(3) == Some("moved")).collect();
    assert_eq!(moved.len(), 1, "{text}");
    let detail = moved[0].split('\t').nth(6).unwrap();
    assert!(detail.starts_with("from=P2 why=lapse-boundary "), "{detail}");
    assert_eq!(replay(detail).unwrap().map(|(t, _)| t), Some(1));

    plugin.sweep_unusable_profiles(&host, &result);
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "not again while it lands");
}

/// The same target held first by the user, then by the machine's load:
/// two waiting lines, not one; the rest ends with one boundary line
/// naming both, and a third look with the same reason adds nothing.
#[test]
fn rebalance_waiting_line_follows_the_reason_and_the_rest_gets_one_boundary_line() {
    // the feed names the accounts by the emails of the "plan" home
    let home = quota_home("plan");
    feed(&home);
    let host = FakeHost::new(home.join("state"));
    let sid = 81u64;
    let mut on_p2 = pane_on_p1(&home, "u-81");
    on_p2.profile_num = 2;
    on_p2.config_dir = Some(home.join(".claude-profile-2").to_string_lossy().into_owned());
    let mut plugin = stranded_plugin(on_p2.clone(), sid);
    let mut beside = on_p2;
    beside.uuid = "u-80".into();
    plugin.last_meta.insert(BESIDE, beside);
    let status = |s| crate::plugins::PaneStatusView { status: s, held: Duration::from_secs(600), quiescent: true };
    host.status.lock().unwrap().insert(sid, status(marspot_agent::state::PaneStatus::AwaitingUser));
    let mut alloc = Allocation::new(events_dir(&marspot::paths::state_root()));
    let result = scan(&plugin, sid, &mut alloc);
    marspot::settings::set_for_test(marspot::settings::Settings { cc_rebalance: marspot::settings::Rebalance::Live, ..Default::default() });
    let lines = |tag: &str| -> Vec<String> { host.logged.lock().unwrap().iter().filter(|(e, _)| e == tag).map(|(_, l)| l.clone()).collect() };

    plugin.focused_sid = Some(sid);
    plugin.host_load = || None;
    plugin.sweep_unusable_profiles(&host, &result);
    plugin.focused_sid = None;
    plugin.host_load = || Some(99.0);
    plugin.sweep_unusable_profiles(&host, &result);
    plugin.sweep_unusable_profiles(&host, &result);
    let waiting = lines("rebalance.waiting");
    assert_eq!(waiting.len(), 2, "{waiting:?}");
    assert!(waiting[0].ends_with("P2 → P1 (lapse-boundary) waits: the user is in it"), "{waiting:?}");
    assert!(waiting[1].ends_with("P2 → P1 (lapse-boundary) waits: the machine is overloaded"), "{waiting:?}");
    assert!(host.submitted.lock().unwrap().is_empty());
    assert!(lines("rebalance.boundary").is_empty(), "the rest goes on");

    host.status.lock().unwrap().insert(sid, status(marspot_agent::state::PaneStatus::Unknown));
    plugin.sweep_unusable_profiles(&host, &result);
    let boundary = lines("rebalance.boundary");
    assert_eq!(boundary.len(), 1, "{boundary:?}");
    assert!(boundary[0].starts_with("sid=81 P2 → P1 (lapse-boundary) rest_s="), "{boundary:?}");
    assert!(boundary[0].contains(" outcome=held why=overloaded seen=user_here@") && boundary[0].contains(",overloaded@"), "{boundary:?}");
}

/// One switch left to the day, a resting move and a planned switch of a
/// pane numbered after it both due in one pass: the pass makes the
/// resting move, and the timed order waits while the next scan, handed
/// over with the day full, leaves none.
#[test]
fn rebalance_one_switch_left_is_one_switch_made_between_a_timed_order_and_a_resting_move() {
    let home = quota_home("plan");
    feed(&home);
    let host = FakeHost::new(home.join("state"));
    let sid = 81u64;
    let mut on_p2 = pane_on_p1(&home, "u-81");
    on_p2.profile_num = 2;
    on_p2.config_dir = Some(home.join(".claude-profile-2").to_string_lossy().into_owned());
    let mut plugin = stranded_plugin(on_p2.clone(), sid);
    let mut beside = on_p2;
    beside.uuid = "u-80".into();
    plugin.last_meta.insert(BESIDE, beside);
    plugin.host_load = || None;
    host.status.lock().unwrap().insert(
        sid,
        crate::plugins::PaneStatusView { status: marspot_agent::state::PaneStatus::AwaitingUser, held: Duration::from_secs(600), quiescent: true },
    );
    let mut alloc = Allocation::new(events_dir(&marspot::paths::state_root()));
    let mut result = scan(&plugin, sid, &mut alloc);
    assert!(result.alloc.as_ref().unwrap().rest.contains_key(&sid), "the resting move is due");
    // a pane the planner ordered off P2, numbered after the resting one
    let timed = 90u64;
    let mut meta = result.new_meta[&BESIDE].clone();
    meta.uuid = "u-90".into();
    result.choices.insert(timed, known());
    result.new_meta.insert(timed, meta.clone());
    plugin.last_meta.insert(timed, meta);
    result.new_models.insert(timed, "opus-5-5".into());
    result.sessions_seen.push(timed);
    result.new_activity.insert(timed, CcActivity::Working);
    result.plan_orders = vec![crate::plugins::claudecode::allocation_exec::Order { sid: timed, from: 2, to: 1, noticed_at: None, exempt: false }];
    // both caps at eight, seven switches made today
    result.day_left = marspot_agent::sched::drive::day::DayLeft::at(8, 8, 7);
    marspot::settings::set_for_test(marspot::settings::Settings { cc_rebalance: marspot::settings::Rebalance::Live, ..Default::default() });

    plugin.sweep_unusable_profiles(&host, &result);
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "one switch: {:?}", host.logged.lock().unwrap());
    assert_eq!(plugin.rebalanced.keys().copied().collect::<Vec<_>>(), vec![sid], "the resting move came first by pane number");
    let held: Vec<String> = host.logged.lock().unwrap().iter().filter(|(e, _)| e == "sched.switch.held").map(|(_, l)| l.clone()).collect();
    assert_eq!(held, ["sid=90 P2 → P1 account=P2 timed: the day's switches are used up"], "{:?}", host.logged.lock().unwrap());

    result.day_left = marspot_agent::sched::drive::day::DayLeft::NONE;
    plugin.rebalanced.clear();
    plugin.sweep_unusable_profiles(&host, &result);
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "the day is full: the timed order waits for the next day");

    // an order that averts a refusal is not held by the day, and takes none of it
    result.plan_orders[0].exempt = true;
    plugin.rebalanced.clear();
    plugin.sweep_unusable_profiles(&host, &result);
    let made: Vec<u64> = host.submitted.lock().unwrap().iter().map(|(s, _)| *s).collect();
    assert_eq!(made, [sid, timed], "{:?}", host.logged.lock().unwrap());
    assert_eq!(plugin.day_left, marspot_agent::sched::drive::day::DayLeft::NONE);
    let dir = super::super::allocation_adapter::events_dir(&marspot::paths::state_root());
    let text: String = fs::read_dir(&dir).unwrap().map(|e| fs::read_to_string(e.unwrap().path()).unwrap()).collect();
    assert!(text.lines().any(|l| l.split('\t').nth(3) == Some("moved") && l.contains("why=plan_exempt")), "{text}");
}

/// The resting pane on P2 and the busy one beside it, moves counting
/// down and switching live; the home is "plan", whose emails the feed
/// names its accounts by.
fn counting_pair() -> (TestHome, FakeHost, ClaudecodePlugin, Allocation) {
    super::super::countdown::count_in_this_test();
    let home = quota_home("plan");
    feed(&home);
    let host = FakeHost::new(home.join("state"));
    let mut on_p2 = pane_on_p1(&home, "u-81");
    on_p2.profile_num = 2;
    on_p2.config_dir = Some(home.join(".claude-profile-2").to_string_lossy().into_owned());
    let mut plugin = stranded_plugin(on_p2.clone(), 81);
    let mut beside = on_p2;
    beside.uuid = "u-80".into();
    plugin.last_meta.insert(BESIDE, beside);
    plugin.host_load = || None;
    host.status.lock().unwrap().insert(81, crate::plugins::PaneStatusView { status: marspot_agent::state::PaneStatus::AwaitingUser, held: Duration::from_secs(600), quiescent: true });
    marspot::settings::set_for_test(marspot::settings::Settings { cc_rebalance: marspot::settings::Rebalance::Live, ..Default::default() });
    let alloc = Allocation::new(events_dir(&marspot::paths::state_root()));
    (home, host, plugin, alloc)
}

/// A5: the planner's order for the busy pane comes on each fresh scan
/// only because the executor hands it over again while the count runs,
/// which the pass asks it to; the pass that sees the count run out moves.
#[test]
fn countdown_a_timed_order_counts_down_across_fresh_scans_and_is_made() {
    let (_home, host, mut plugin, mut alloc) = counting_pair();
    let ordered = |plugin: &ClaudecodePlugin, alloc: &mut Allocation| {
        let mut result = scan(plugin, 81, alloc);
        result.plan_orders = vec![crate::plugins::claudecode::allocation_exec::Order { sid: BESIDE, from: 2, to: 1, noticed_at: None, exempt: false }];
        result
    };
    let submitted_80 = |host: &FakeHost| host.submitted.lock().unwrap().iter().filter(|(s, _)| *s == BESIDE).count();
    for _ in 0..2 {
        plugin.sweep_unusable_profiles(&host, &ordered(&plugin, &mut alloc));
        assert_eq!(submitted_80(&host), 0, "the count runs first");
        assert_eq!(crate::plugins::claudecode::allocation_exec::take_counting(), vec![BESIDE], "the executor is asked to hand it over again");
    }
    let shown = super::countdowns::said(&host, "svc.switch.countdown.shown");
    assert_eq!(shown.iter().filter(|l| l.starts_with("sid=80 row=A5 ")).count(), 1, "one count, asked again: {shown:?}");
    assert!(!super::countdowns::said(&host, "svc.switch.countdown.withdrawn").iter().any(|l| l.starts_with("sid=80 ")));
    super::countdowns::age(&mut plugin, BESIDE, 5_000);
    plugin.sweep_unusable_profiles(&host, &ordered(&plugin, &mut alloc));
    assert_eq!(submitted_80(&host), 1, "{:?}", host.logged.lock().unwrap());
    assert!(super::countdowns::said(&host, "svc.switch.countdown.done").iter().any(|l| l.starts_with("sid=80 row=A5 ")));
}

/// A6: the resting move is decided again on each fresh scan, and made
/// on the one that sees its count run out.
#[test]
fn countdown_a_resting_move_counts_down_across_fresh_scans_and_is_made() {
    let (_home, host, mut plugin, mut alloc) = counting_pair();
    let result = scan(&plugin, 81, &mut alloc);
    assert!(result.alloc.as_ref().unwrap().rest.contains_key(&81), "the resting move is due");
    plugin.sweep_unusable_profiles(&host, &result);
    assert!(host.submitted.lock().unwrap().is_empty(), "the count runs first");
    let result = scan(&plugin, 81, &mut alloc);
    assert!(result.alloc.as_ref().unwrap().rest.contains_key(&81), "decided again");
    plugin.sweep_unusable_profiles(&host, &result);
    assert!(!super::countdowns::said(&host, "svc.switch.countdown.withdrawn").iter().any(|l| l.starts_with("sid=81 ")));
    super::countdowns::age(&mut plugin, 81, 5_000);
    plugin.sweep_unusable_profiles(&host, &scan(&plugin, 81, &mut alloc));
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "{:?}", host.logged.lock().unwrap());
    assert!(super::countdowns::said(&host, "svc.switch.countdown.done").iter().any(|l| l.starts_with("sid=81 row=A6 ")));
}

#[path = "duplicate_login.rs"]
mod duplicate_login;

#[path = "core_fill.rs"]
mod core_fill;

/// The same resting pane with background work running: the work holds
/// the move only while the week saved does not beat the rewrite.  P1's
/// lapsing week pays for it many times over, so the pane goes, tagged
/// as a move between turns, and is told its background work was ended.
#[test]
fn rebalance_lapse_move_ends_background_work_when_it_pays_and_says_so() {
    let home = quota_home("plan");
    feed(&home);
    let host = FakeHost::new(home.join("state"));
    let sid = 81u64;
    let mut on_p2 = pane_on_p1(&home, "u-81");
    on_p2.profile_num = 2;
    on_p2.config_dir = Some(home.join(".claude-profile-2").to_string_lossy().into_owned());
    let mut plugin = stranded_plugin(on_p2.clone(), sid);
    let mut beside = on_p2;
    beside.uuid = "u-80".into();
    plugin.last_meta.insert(BESIDE, beside);
    plugin.host_load = || None;
    host.status.lock().unwrap().insert(
        sid,
        crate::plugins::PaneStatusView { status: marspot_agent::state::PaneStatus::AwaitingUser, held: Duration::from_secs(600), quiescent: true },
    );
    let mut alloc = Allocation::new(events_dir(&marspot::paths::state_root()));
    let mut result = scan(&plugin, sid, &mut alloc);
    result.new_vetoes.insert(sid, (true, false));
    marspot::settings::set_for_test(marspot::settings::Settings { cc_rebalance: marspot::settings::Rebalance::Live, ..Default::default() });
    plugin.sweep_unusable_profiles(&host, &result);
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "{:?}", host.logged.lock().unwrap());
    let sent = host.sent.lock().unwrap().clone();
    assert!(sent[0].1.contains(".claude-profile-1") && sent[0].1.contains("后台任务"), "told its background work ended: {:?}", sent[0].1);
    let ended: Vec<String> = host.logged.lock().unwrap().iter().filter(|(e, _)| e == "rebalance.lapse_ended").map(|(_, l)| l.clone()).collect();
    assert_eq!(ended.len(), 1, "{ended:?}");
    assert!(ended[0].starts_with("sid=81 P2 → P1 (lapse-inflight) ended tasks="), "{ended:?}");
    let dir = events_dir(&marspot::paths::state_root());
    let text: String = fs::read_dir(&dir).unwrap().map(|e| fs::read_to_string(e.unwrap().path()).unwrap()).collect();
    let moved: Vec<&str> = text.lines().filter(|l| l.split('\t').nth(3) == Some("moved")).collect();
    assert!(moved.len() == 1 && moved[0].contains("why=lapse-inflight "), "{moved:?}");
}
