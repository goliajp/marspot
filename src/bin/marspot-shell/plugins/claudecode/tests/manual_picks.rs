//! A pane a person placed by hand stays there: an old Fable mark, the
//! feed reading Fable spent where it runs Opus, and the planner do not
//! move it; a refusal of the model it runs, newer than the pick, or its
//! account's week renewing ends that.

use super::super::fable_need::Ask;
use super::*;

fn now() -> i64 {
    SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

/// P1's Fable is spent, P2's is not; both have room for Opus.
fn feed(home: &std::path::Path, tag: &str) {
    feed_week(home, tag, 4102444800, "2026-11-20T00:00:00+00:00");
}

/// As `feed`, P1's week ending at `p1_week`.
/// `read`: when the accounts were read.
fn feed_week(home: &std::path::Path, tag: &str, p1_week: u64, read: &str) {
    let account = |n: u8, fable: f64, reset: u64| {
        let week = if n == 1 { p1_week } else { reset };
        format!(
            r#"{{"name":"A{n}","email":"{tag}{n}@example","status":"allowed","utilization_5h":null,
                "utilization_7d":0.3,"reset_5h":null,"reset_7d":{week},"tier":"default_claude_max_20x",
                "collected_at":"{read}","as_of_7d":"{read}",
                "model_limits":[{{"label":"Fable","utilization":{fable},"reset":{reset}}}]}}"#
        )
    };
    let text = format!(r#"{{"generated_at": "2026-11-20T00:00:00+00:00", "accounts": [{}, {}]}}"#, account(1, 1.0, 4102444800), account(2, 0.1, 4102444900));
    fs::write(usage_feed(home), text).unwrap();
}

fn on_opus(uuid: &str) {
    fs::write(model_push_dir().join(uuid), "opus-5-5\n/t/x.jsonl\nmedium\npids=1\nid=claude-opus-5-5\n").unwrap();
}

fn rebalance(mode: marspot::settings::Rebalance) {
    marspot::settings::set_for_test(marspot::settings::Settings { cc_rebalance: mode, ..Default::default() });
}

/// The pane's scan as the resumed conversation reads it: the Fable
/// refusal its background agent met before the pick is still there.
fn scan_with_old_refusal(sid: u64, at: i64) -> ScanResult {
    let mut result = scan_of(sid, CcActivity::AwaitingUser);
    result.agent_refused.insert(sid, quota::Refusal { at, model: "fable-5-2".into(), logged_out: false, window: quota::Window::Week });
    result.fable_refused.insert(sid, Ask { at, agent: Some("a".into()) });
    result
}

fn said(host: &FakeHost, sid: u64, event: &str) -> usize {
    let tag = format!("sid={sid} ");
    host.logged.lock().unwrap().iter().filter(|(e, l)| e == event && l.contains(&tag)).count()
}

/// A pane on P1 running Opus, marked as a Fable pane by a refusal ten
/// minutes ago.
fn marked_pane(home: &std::path::Path, uuid: &str, sid: u64) -> ClaudecodePlugin {
    on_opus(uuid);
    let mut plugin = stranded_plugin(pane_on_p1(home, uuid), sid);
    plugin.fable_need.note(sid, &Ask { at: now() - 600, agent: Some("a".into()) }, now() - 600);
    plugin.fable_need.told(sid);
    plugin
}

#[test]
fn a_marked_pane_picked_by_hand_onto_spent_fable_is_not_moved() {
    let home = quota_home("pick-stays");
    feed(&home, "pick-stays");
    rebalance(marspot::settings::Rebalance::Live);
    let host = FakeHost::new(home.join("state"));
    let sid = 91u64;
    host.set_status(sid, idle_view(Duration::from_secs(600)));

    // without the pick, the mark moves it off P1 at once
    let mut unpicked = marked_pane(&home, "u-91", sid);
    sweep(&mut unpicked, &host, &mut scan_with_old_refusal(sid, now() - 600));
    assert_eq!(said(&host, sid, "quota.moving.told"), 1, "{:?}", host.logged.lock().unwrap());
    host.logged.lock().unwrap().clear();

    // a pick inside the refusal path's minute calls its move off
    unpicked.picked_by_hand(&host, sid, now(), None);
    assert!(host.logged.lock().unwrap().iter().any(|(e, l)| e == "quota.moving.cancelled" && l.contains("why=picked")), "{:?}", host.logged.lock().unwrap());
    assert!(unpicked.stranded.get(&sid).is_none_or(|t| t.told.is_none()));
    host.logged.lock().unwrap().clear();

    let mut plugin = marked_pane(&home, "u-91", sid);
    plugin.picked_by_hand(&host, sid, now() - 5, None);
    assert!(!plugin.fable_need.marked(sid), "the pick drops the mark");
    for _ in 0..4 {
        sweep_after_notice(&mut plugin, &host, &mut scan_with_old_refusal(sid, now() - 600));
    }
    // a background agent refused Fable after the pick: not the model it runs
    let mut later = scan_with_old_refusal(sid, now());
    sweep_after_notice(&mut plugin, &host, &mut later);
    assert_eq!(said(&host, sid, "quota.moving.told"), 0, "{:?}", host.logged.lock().unwrap());
    assert_eq!(said(&host, sid, "quota.moving"), 0);
    assert!(host.submitted.lock().unwrap().is_empty(), "not moved");
    assert!(plugin.picks.at(sid).is_some(), "still where the person put it");
    // every resting and planned move is held by the table's P2 column
    let rule = |what: &str| host.logged.lock().unwrap().iter().any(|(e, l)| e == "svc.switch.rule" && l.contains(&format!("sid={sid} ")) && l.contains(what));
    assert!(rule("row=A4,A5,A6,A7 col=P2 verdict=hold why=picked"), "{:?}", host.logged.lock().unwrap());
}

#[test]
fn a_refusal_of_its_own_model_after_the_pick_moves_it() {
    let home = quota_home("pick-lifted");
    feed(&home, "pick-lifted");
    rebalance(marspot::settings::Rebalance::Off);
    let host = FakeHost::new(home.join("state"));
    let sid = 92u64;
    let mut plugin = marked_pane(&home, "u-92", sid);
    plugin.picked_by_hand(&host, sid, now() - 5, None);
    sweep_after_notice(&mut plugin, &host, &mut scan_with_old_refusal(sid, now() - 600));
    assert!(host.submitted.lock().unwrap().is_empty());

    // an Opus refusal from before the pick still does not count
    let refused = |at| Some(quota::Refusal { at, model: "opus-5-5".into(), logged_out: false, window: quota::Window::Week });
    plugin.last_meta.get_mut(&sid).unwrap().refused_at = refused(now() - 60);
    sweep_after_notice(&mut plugin, &host, &mut scan_of(sid, CcActivity::AwaitingUser));
    assert!(host.submitted.lock().unwrap().is_empty(), "refused before the pick");
    let rule = |what: &str| host.logged.lock().unwrap().iter().any(|(e, l)| e == "svc.switch.rule" && l.contains(&format!("sid={sid} ")) && l.contains(what));
    assert!(rule("row=A1 col=P2 verdict=hold why=picked"), "{:?}", host.logged.lock().unwrap());

    plugin.last_meta.get_mut(&sid).unwrap().refused_at = refused(now());
    sweep_after_notice(&mut plugin, &host, &mut scan_of(sid, CcActivity::AwaitingUser));
    assert_eq!(said(&host, sid, "quota.pick_lifted"), 1, "{:?}", host.logged.lock().unwrap());
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "moved for the refusal");
    let person = |what: &str| host.logged.lock().unwrap().iter().any(|(e, l)| e == "svc.switch.person" && l.contains(&format!("sid={sid} ")) && l.contains(what));
    assert!(person("col=P2 on=1 why=picked") && person("col=P2 on=0 why=refused"), "{:?}", host.logged.lock().unwrap());
    assert!(host.sent.lock().unwrap()[0].1.contains(".claude-profile-2"));
    assert!(plugin.picks.at(sid).is_none());

    // the resumed conversation's Fable refusal from before the pick, read
    // again after the pick ended, does not make it a Fable pane again
    sweep(&mut plugin, &host, &mut scan_with_old_refusal(sid, now() - 600));
    assert!(!plugin.fable_need.marked(sid), "the pick time stays the floor");
    assert!(plugin.picks.floor(sid).is_some());
    sweep(&mut plugin, &host, &mut scan_with_old_refusal(sid, now() + 1));
    assert!(plugin.fable_need.marked(sid), "a refusal after the pick still marks it");
}

#[test]
fn a_pick_ends_when_its_accounts_week_renews() {
    let home = quota_home("pick-week");
    // read after the pick: a week read before a pick says nothing about it
    let read = crate::plugins::usage::iso_utc(now() + 1);
    feed_week(&home, "pick-week", 4102444800, &read);
    rebalance(marspot::settings::Rebalance::Off);
    let host = FakeHost::new(home.join("state"));
    let sid = 94u64;
    let mut plugin = marked_pane(&home, "u-94", sid);
    plugin.picked_by_hand(&host, sid, now() - 5, Some(1));
    sweep(&mut plugin, &host, &mut scan_of(sid, CcActivity::AwaitingUser));
    sweep(&mut plugin, &host, &mut scan_of(sid, CcActivity::AwaitingUser));
    assert!(plugin.picks.at(sid).is_some(), "the same week");
    assert_eq!(said(&host, sid, "quota.pick_lifted"), 0);

    feed_week(&home, "pick-week", 4102444800 + 7 * 86_400, &read);
    sweep(&mut plugin, &host, &mut scan_of(sid, CcActivity::AwaitingUser));
    assert_eq!(said(&host, sid, "quota.pick_lifted"), 1, "{:?}", host.logged.lock().unwrap());
    assert!(plugin.picks.at(sid).is_none() && plugin.picks.floor(sid).is_some());
    let ended = host.logged.lock().unwrap().iter().any(|(e, l)| e == "svc.switch.person" && l == &format!("sid={sid} col=P2 on=0 why=week_renewed"));
    assert!(ended, "{:?}", host.logged.lock().unwrap());
}

#[test]
fn a_pick_outlives_a_scan_that_misses_its_pane() {
    let home = quota_home("pick-missed");
    feed(&home, "pick-missed");
    rebalance(marspot::settings::Rebalance::Off);
    let host = FakeHost::new(home.join("state"));
    let sid = 95u64;
    let mut plugin = marked_pane(&home, "u-95", sid);
    plugin.picked_by_hand(&host, sid, now() - 5, None);
    // after a restart the panes reattach: a scan that saw only another pane
    let mut early = scan_of(sid, CcActivity::AwaitingUser);
    early.sessions_seen = vec![sid + 1];
    sweep(&mut plugin, &host, &mut early);
    assert!(plugin.picks.at(sid).is_some(), "not known to be closed");
    plugin.persist_picks(&host);
    let mut again = stranded_plugin(pane_on_p1(&home, "u-95"), sid);
    again.load_picks(&host);
    assert!(again.picks.at(sid).is_some(), "nor dropped on disk");
}

#[test]
fn a_pick_survives_the_shell_restarting_and_a_model_confirmed_is_one() {
    let home = quota_home("pick-reload");
    feed(&home, "pick-reload");
    rebalance(marspot::settings::Rebalance::Off);
    let host = FakeHost::new(home.join("state"));
    let sid = 93u64;
    let mut plugin = marked_pane(&home, "u-93", sid);
    super::super::model_guard::confirmed(sid);
    sweep(&mut plugin, &host, &mut scan_with_old_refusal(sid, now() - 600));
    let at = plugin.picks.at(sid).expect("a /model typed in the pane is a pick");
    assert!(!plugin.fable_need.marked(sid));
    assert!(host.submitted.lock().unwrap().is_empty());

    let mut again = stranded_plugin(pane_on_p1(&home, "u-93"), sid);
    again.load_picks(&host);
    assert_eq!(again.picks.at(sid), Some(at));
    again.load_fable_need(&host);
    assert!(!again.fable_need.marked(sid), "the dropped mark stays dropped");
}
