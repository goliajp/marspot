//! Six Fable panes and one plain pane on an account whose Fable window
//! is nearly full, the worker's valuation of moving them stood in for:
//! the sweep tells the best move that nothing holds back a minute ahead
//! and makes it then, one at a time; a working pane, one that changed
//! account within the dwell and a full day wait; a move no longer worth
//! making is called off.  Unless `sched.value_moves` says `live` the
//! moves are only logged.

use marspot_term::id_hash::IdMap;
use super::*;
use crate::plugins::claudecode::allocation_adapter::{Allocation, events_dir};
use crate::plugins::claudecode::allocation_inputs::snapshot;
use marspot_agent::sched::drive::day::DayLeft;
use marspot_agent::sched::drive::spread::Need;
use marspot_agent::sched::level2::objective::J;
use marspot_agent::sched::level2::value::Valued;

const FABLE: [u64; 6] = [81, 82, 83, 84, 85, 86];
const PLAIN: u64 = 87;
const WORKING: [u64; 2] = [83, 86];

/// `t` as the feed writes it, UTC.
fn iso(t: i64) -> String {
    let (days, secs) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    // civil date from days since 1970-01-01
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}+00:00", secs / 3600, secs / 60 % 60, secs % 60)
}

/// Rows of (profile, status, week used, Fable used); the crowded
/// account renews in two days, the others in a hundred hours.
fn feed(home: &Path, rows: &[(u8, &str, f64, f64)]) {
    let now = crate::plugins::claudecode::rooms::unix_now();
    let at = iso(now);
    let accounts: Vec<String> = rows
        .iter()
        .map(|(p, status, week, fable)| {
            let reset = now + if *p == 7 { 48 } else { 100 } * 3600;
            format!(
                r#"{{"name":"Claude {p}","email":"spread{p}@example","status":"{status}","utilization_5h":null,
                    "utilization_7d":{week},"reset_5h":null,"reset_7d":{reset},"tier":"default_claude_max_20x",
                    "collected_at":"{at}","model_limits":[{{"label":"Fable","utilization":{fable},"reset":{reset}}}]}}"#
            )
        })
        .collect();
    fs::write(usage_feed(home), format!(r#"{{"generated_at":"{at}","accounts":[{}]}}"#, accounts.join(","))).unwrap();
}

fn after(home: &Path) {
    feed(home, &[(2, "allowed", 0.30, 0.0), (3, "allowed", 0.0, 0.0), (7, "allowed", 0.60, 0.95)]);
}

/// The home, with profiles 3 and 7 beside the two `quota_home` makes,
/// and the plugin with every pane bound to P7.
fn setup() -> (TestHome, FakeHost, ClaudecodePlugin) {
    let home = quota_home("spread");
    for n in [3u8, 7] {
        fs::create_dir_all(home.join(format!(".claude-profile-{n}/sessions"))).unwrap();
        let json = format!("{{\"oauthAccount\": {{\"emailAddress\": \"spread{n}@example\"}}}}");
        fs::write(home.join(format!(".claude-profile-{n}/.claude.json")), json).unwrap();
    }
    let push = model_push_dir();
    let host = FakeHost::new(home.join("state"));
    let mut plugin: Option<ClaudecodePlugin> = None;
    for sid in FABLE.into_iter().chain([PLAIN]) {
        let uuid = format!("u-{sid}");
        let id = if sid == PLAIN { "opus-5-5" } else { "fable-5-2" };
        fs::write(push.join(&uuid), format!("{id}\n/t/x.jsonl\nmedium\npids=1\nid=claude-{id}\n")).unwrap();
        let mut meta = pane_on_p1(&home, &uuid);
        meta.profile_num = 7;
        meta.config_dir = Some(home.join(".claude-profile-7").to_string_lossy().into_owned());
        match plugin.as_mut() {
            None => plugin = Some(stranded_plugin(meta, sid)),
            Some(p) => drop(p.last_meta.insert(sid, meta)),
        }
        if !WORKING.contains(&sid) {
            host.set_status(sid, idle_view(Duration::from_secs(600)));
        }
    }
    let mut plugin = plugin.unwrap();
    plugin.host_load = || None;
    live(marspot::settings::AgentAllocation::Live);
    (home, host, plugin)
}

/// Rebalancing live, and the moves off the wrong kind of room as `value_moves` says.
fn live(value_moves: marspot::settings::AgentAllocation) {
    let mut s = marspot::settings::Settings { cc_rebalance: marspot::settings::Rebalance::Live, ..Default::default() };
    s.sched.value_moves = value_moves;
    marspot::settings::set_for_test(s);
}

/// The scan as the worker hands it over, the allocation's own resting
/// moves left out, and `moves` (pane, target, value) standing in for its
/// valuation.
fn scan(plugin: &ClaudecodePlugin, alloc: &mut Allocation, day_left: DayLeft, moves: &[(u64, u8, f64)]) -> ScanResult {
    let mut result = scan_of(PLAIN, CcActivity::AwaitingUser);
    for sid in FABLE {
        result.sessions_seen.push(sid);
        let working = WORKING.contains(&sid);
        result.new_activity.insert(sid, if working { CcActivity::Working } else { CcActivity::AwaitingUser });
        result.new_vetoes.insert(sid, (working, false));
        result.new_models.insert(sid, "fable-5-2".into());
    }
    for (s, m) in &plugin.last_meta {
        result.new_meta.insert(*s, m.clone());
    }
    (result.usage, result.choices) = quota_inputs(&result.new_meta);
    let now = crate::plugins::claudecode::rooms::unix_now();
    alloc.observe(&snapshot(&result, &HashMap::new(), &IdMap::default(), now));
    let mut view = alloc.view.take().expect("a view");
    view.rest.clear();
    view.spread = moves.iter().map(|&(sid, to, value)| Valued { sid, from: 7, to, need: Need::Fable, before: J::default(), after: J::default(), switch: 0.001, value }).collect();
    result.alloc = Some(view);
    result.day_left = day_left;
    result
}

fn lines(host: &FakeHost, tag: &str) -> Vec<String> {
    host.logged.lock().unwrap().iter().filter(|(e, _)| e == tag).map(|(_, l)| l.clone()).collect()
}

/// The notice's minute passes.
fn minute_on(plugin: &mut ClaudecodePlugin) {
    let told = plugin.leave.spread_told.as_mut().expect("a move is noticed");
    told.2 = Instant::now().checked_sub(Duration::from_secs(61)).unwrap();
}

/// The working pane is worth most; the plain pane is not valued at all.
const MOVES: [(u64, u8, f64); 5] = [(83, 2, 0.004), (81, 2, 0.003), (82, 3, 0.003), (84, 2, 0.002), (85, 3, 0.002)];

#[test]
fn spread_rooms_tells_the_best_resting_move_and_makes_it_a_minute_later() {
    let (home, host, mut plugin) = setup();
    let mut alloc = Allocation::new(events_dir(&marspot::paths::state_root()));
    after(&home);
    let result = scan(&plugin, &mut alloc, FULL_DAY, &MOVES);
    plugin.sweep_unusable_profiles(&host, &result);
    let waits = lines(&host, "quota.spread_waits");
    assert!(waits.len() == 1 && waits[0].starts_with("sid=83 ") && waits[0].ends_with("waits: it is working"), "{waits:?}");
    let told = lines(&host, "quota.spread_told");
    assert!(told.len() == 1 && told[0].starts_with("sid=81 P7 → P2 need=room_fable value=0.00300"), "{told:?}");
    assert!(host.submitted.lock().unwrap().is_empty(), "told first");

    plugin.sweep_unusable_profiles(&host, &result);
    assert!(host.submitted.lock().unwrap().is_empty(), "within the minute");
    assert_eq!(lines(&host, "quota.spread_told").len(), 1, "one at a time");
    minute_on(&mut plugin);
    plugin.sweep_unusable_profiles(&host, &result);
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "{:?}", host.logged.lock().unwrap());
    assert!(host.sent.lock().unwrap()[0].1.contains(".claude-profile-2"));
    let dir = events_dir(&marspot::paths::state_root());
    let text: String = fs::read_dir(&dir).unwrap().map(|e| fs::read_to_string(e.unwrap().path()).unwrap()).collect();
    let moved: Vec<&str> = text.lines().filter(|l| l.split('\t').nth(3) == Some("moved")).filter_map(|l| l.split('\t').nth(6)).collect();
    assert_eq!(moved, ["from=P7 why=room_fable value=0.00300 switch=0.00100"], "{text}");
    assert_eq!(plugin.day_left.fleet, FULL_DAY.fleet - 1, "the move counts against the day");

    // while it lands nothing else is told
    plugin.sweep_unusable_profiles(&host, &result);
    assert_eq!(lines(&host, "quota.spread_told").len(), 1);
    // landed, the next is told
    plugin.last_meta.get_mut(&81).unwrap().profile_num = 2;
    let result = scan(&plugin, &mut alloc, FULL_DAY, &MOVES[2..]);
    plugin.sweep_unusable_profiles(&host, &result);
    let told = lines(&host, "quota.spread_told");
    assert!(told.len() == 2 && told[1].starts_with("sid=82 P7 → P3"), "{told:?}");
    // valued again as not worth it, it is called off
    let result = scan(&plugin, &mut alloc, FULL_DAY, &[(82, 3, -0.001)]);
    plugin.sweep_unusable_profiles(&host, &result);
    assert_eq!(lines(&host, "quota.spread_called_off"), ["sid=82 → P3: it is no longer worth making"]);
    assert!(plugin.leave.spread_told.is_none());
    assert_eq!(host.submitted.lock().unwrap().len(), 1);
}

#[test]
fn spread_rooms_a_recent_change_of_account_and_a_full_day_hold_the_move() {
    let (home, host, mut plugin) = setup();
    let mut alloc = Allocation::new(events_dir(&marspot::paths::state_root()));
    after(&home);
    let mut result = scan(&plugin, &mut alloc, FULL_DAY, &MOVES[1..2]);
    let now = crate::plugins::claudecode::rooms::unix_now();
    result.alloc.as_mut().unwrap().left.insert(81, (5, now - 3600));
    plugin.sweep_unusable_profiles(&host, &result);
    let waits = lines(&host, "quota.spread_waits");
    assert!(waits.len() == 1 && waits[0].ends_with("waits: it changed account within the dwell"), "{waits:?}");

    let result = scan(&plugin, &mut alloc, DayLeft::NONE, &MOVES[1..2]);
    plugin.sweep_unusable_profiles(&host, &result);
    let waits = lines(&host, "quota.spread_waits");
    assert!(waits.len() == 2 && waits[1].ends_with("waits: the day's switches are used up"), "{waits:?}");
    assert!(lines(&host, "quota.spread_told").is_empty());
    assert!(host.submitted.lock().unwrap().is_empty());
}

#[test]
fn spread_rooms_by_default_logs_the_best_move_and_makes_none() {
    let (home, host, mut plugin) = setup();
    live(marspot::settings::Settings::default().sched.value_moves);
    let mut alloc = Allocation::new(events_dir(&marspot::paths::state_root()));
    after(&home);
    let result = scan(&plugin, &mut alloc, FULL_DAY, &MOVES);
    for _ in 0..2 {
        plugin.sweep_unusable_profiles(&host, &result);
    }
    let would = lines(&host, "quota.spread_would_move");
    assert!(would.len() == 1 && would[0].starts_with("sid=81 P7 → P2 need=room_fable value=0.00300"), "{would:?}");
    assert!(lines(&host, "quota.spread_told").is_empty());
    assert!(plugin.leave.spread_told.is_none());
    assert!(host.submitted.lock().unwrap().is_empty());
    assert!(host.sent.lock().unwrap().is_empty(), "no switch is sent");
    assert_eq!(plugin.day_left.fleet, FULL_DAY.fleet, "nothing counts against the day");
}

/// A7: the noticed move is asked about on each fresh scan, and made on
/// the one that sees its count run out.
#[test]
fn countdown_a_spread_move_counts_down_across_fresh_scans() {
    let (home, host, mut plugin) = setup();
    super::super::countdown::count_in_this_test();
    let mut alloc = Allocation::new(events_dir(&marspot::paths::state_root()));
    after(&home);
    plugin.sweep_unusable_profiles(&host, &scan(&plugin, &mut alloc, FULL_DAY, &MOVES));
    assert_eq!(lines(&host, "quota.spread_told").len(), 1);
    minute_on(&mut plugin);
    for _ in 0..2 {
        plugin.sweep_unusable_profiles(&host, &scan(&plugin, &mut alloc, FULL_DAY, &MOVES));
        assert!(host.submitted.lock().unwrap().is_empty(), "the count runs first");
    }
    let shown = lines(&host, "svc.switch.countdown.shown");
    assert!(shown.len() == 1 && shown[0].starts_with("sid=81 row=A7 "), "{shown:?}");
    super::countdowns::age(&mut plugin, 81, 5_000);
    plugin.sweep_unusable_profiles(&host, &scan(&plugin, &mut alloc, FULL_DAY, &MOVES));
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "{:?}", host.logged.lock().unwrap());
    assert!(lines(&host, "svc.switch.countdown.done").iter().any(|l| l.starts_with("sid=81 row=A7 ")));
}
