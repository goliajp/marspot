//! A refused pane the planner's executor already told of a switch moves
//! by that notice (`steer`): delivered, still on its way, or, when its
//! target stopped answering, toward the choice made now.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use marspot_agent::sched::level2::exec::NOTICE_S;

use super::*;
use crate::plugins::claudecode::allocation_exec::{Told, tell};

/// The executor told `sid`, on P1, `ago` seconds ago that it moves to
/// `to`; the inbox has taken the notice when `delivered`.
fn executor_told(sid: u64, to: u8, ago: i64, delivered: bool) -> Arc<AtomicBool> {
    let d = Arc::new(AtomicBool::new(delivered));
    let at = crate::plugins::claudecode::rooms::unix_now() - ago;
    tell(Told { sid, from: 1, to, at, delivered: Arc::clone(&d) });
    d
}

fn said(host: &FakeHost, sid: u64, tag: &str) -> Vec<String> {
    let me = format!("sid={sid} ");
    host.logged.lock().unwrap().iter().filter(|(e, l)| e == tag && l.contains(&me)).map(|(_, l)| l.clone()).collect()
}

/// The told move's minute is over.
fn minute_passes(plugin: &mut ClaudecodePlugin, sid: u64) {
    if let Some((_, at)) = plugin.stranded.get_mut(&sid).and_then(|t| t.told.as_mut()) {
        *at -= NOTICE_S;
    }
}

#[test]
fn a_refused_pane_moves_by_the_executors_delivered_notice_at_its_deadline() {
    let home = quota_home("steer-normal");
    let host = FakeHost::new(home.join("state"));
    let sid = 77u64;
    let mut plugin = stranded_plugin(pane_on_p1(&home, "u-77"), sid);
    let mut scan = scan_of(sid, CcActivity::AwaitingUser);
    executor_told(sid, 2, 30, true);
    sweep(&mut plugin, &host, &mut scan);
    assert!(host.submitted.lock().unwrap().is_empty(), "the notice's minute is not over");
    assert_eq!(plugin.stranded.get(&sid).and_then(|s| s.told).map(|t| t.0), Some(2));
    let late = said(&host, sid, "sched.switch.late_after_refusal");
    assert!(late.len() == 1 && late[0].contains("P1 → P2") && late[0].ends_with("gone=0"), "{late:?}");
    minute_passes(&mut plugin, sid);
    sweep(&mut plugin, &host, &mut scan);
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "moved at the executor's deadline");
    assert!(said(&host, sid, "quota.moving.told").is_empty(), "no second notice");
    assert!(said(&host, sid, "quota.moving.cancelled").is_empty(), "no word to carry on");
}

#[test]
fn a_refused_pane_moves_by_a_notice_taken_over_on_its_way_once_the_inbox_takes_it() {
    let home = quota_home("steer-in-flight");
    let host = FakeHost::new(home.join("state"));
    let sid = 78u64;
    let mut plugin = stranded_plugin(pane_on_p1(&home, "u-78"), sid);
    let mut scan = scan_of(sid, CcActivity::AwaitingUser);
    let delivered = executor_told(sid, 2, 10, false);
    sweep(&mut plugin, &host, &mut scan);
    assert!(host.submitted.lock().unwrap().is_empty());
    // the executor's send lands after the refusal path took the notice over
    delivered.store(true, Ordering::Relaxed);
    minute_passes(&mut plugin, sid);
    sweep(&mut plugin, &host, &mut scan);
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "the delivery is the refusal path's to see");
    assert!(said(&host, sid, "quota.moving.told").is_empty() && said(&host, sid, "quota.moving.cancelled").is_empty());
}

#[test]
fn a_notice_taken_over_whose_target_stopped_answering_is_told_once_of_the_new_target() {
    let home = quota_home("steer-retarget");
    let host = FakeHost::new(home.join("state"));
    let sid = 79u64;
    let mut plugin = stranded_plugin(pane_on_p1(&home, "u-79"), sid);
    let mut scan = scan_of(sid, CcActivity::AwaitingUser);
    // P9 is no account the feed lists: it cannot take the pane
    executor_told(sid, 9, 30, true);
    sweep(&mut plugin, &host, &mut scan);
    assert!(said(&host, sid, "sched.switch.late_after_refusal").first().is_some_and(|l| l.ends_with("gone=1")));
    let told = said(&host, sid, "quota.moving.told");
    assert!(told.len() == 1 && told[0].contains("P1 → P2"), "{told:?}");
    assert_eq!(plugin.stranded.get(&sid).map(|s| (s.told.map(|t| t.0), s.switch_failed)), Some((Some(2), 0)));
    sweep(&mut plugin, &host, &mut scan);
    assert_eq!(said(&host, sid, "quota.moving.told").len(), 1, "told once");
    assert!(host.submitted.lock().unwrap().is_empty(), "the new notice's minute runs");
}

#[test]
fn a_notice_taken_over_whose_target_stopped_answering_ends_in_carry_on_when_the_pane_is_held() {
    let home = quota_home("steer-hold");
    let host = FakeHost::new(home.join("state"));
    let sid = 80u64;
    let mut plugin = stranded_plugin(pane_on_p1(&home, "u-80"), sid);
    // two moves already made in this refusal, the last just now: it cools down
    plugin.stranded.insert(sid, crate::plugins::claudecode::bind_meta::Stranding { moves: 2, switch_failed: 1, ..Default::default() });
    plugin.moved_at.insert(sid, Instant::now());
    let mut scan = scan_of(sid, CcActivity::AwaitingUser);
    executor_told(sid, 9, 30, true);
    sweep(&mut plugin, &host, &mut scan);
    let off = said(&host, sid, "quota.moving.cancelled");
    assert!(off.len() == 1 && off[0].ends_with("P1 → P9 why=cooling down told=1"), "{off:?}");
    assert_eq!(plugin.stranded.get(&sid).map(|s| (s.told, s.switch_failed)), Some((None, 0)));
    assert!(said(&host, sid, "quota.moving.told").is_empty() && host.submitted.lock().unwrap().is_empty());
}

#[test]
fn a_refused_pane_on_a_second_number_takes_over_the_notice_its_account_was_given() {
    let home = quota_home("steer-second");
    // P7 is a second login of P1's account, which the executor names P1
    fs::create_dir_all(home.join(".claude-profile-7/sessions")).unwrap();
    fs::write(home.join(".claude-profile-7/.claude.json"), "{\n  \"oauthAccount\": {\n    \"emailAddress\": \"steer-second1@example\"\n  }\n}").unwrap();
    store_login(&home, 7);
    let host = FakeHost::new(home.join("state"));
    let sid = 81u64;
    let mut meta = pane_on_p1(&home, "u-81");
    meta.profile_num = 7;
    meta.config_dir = Some(home.join(".claude-profile-7").to_string_lossy().into_owned());
    let mut plugin = stranded_plugin(meta, sid);
    let mut scan = scan_of(sid, CcActivity::AwaitingUser);
    executor_told(sid, 2, 30, true);
    sweep(&mut plugin, &host, &mut scan);
    let late = said(&host, sid, "sched.switch.late_after_refusal");
    assert!(late.len() == 1 && late[0].starts_with("sid=81 P7 → P2 account=P1 ") && late[0].ends_with("gone=0"), "{late:?} {:?}", host.logged.lock().unwrap());
    assert_eq!(plugin.stranded.get(&sid).and_then(|s| s.told).map(|t| t.0), Some(2));
    assert!(said(&host, sid, "quota.moving.told").is_empty(), "no second notice");
    minute_passes(&mut plugin, sid);
    sweep(&mut plugin, &host, &mut scan);
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "moved at the executor's deadline");
    assert!(host.sent.lock().unwrap()[0].1.contains(".claude-profile-2"));
}
