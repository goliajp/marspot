//! An automatic move of a claude pane counts down five seconds over the
//! pane first: the move is made when the count runs out, a cancel holds
//! it until its retry is due and judges it again then, and a pick or a
//! start by hand cancels it without counting as one.

use marspot::shell_proto::{CancelBy, CountdownEnd};
use marspot_agent::switch::rules::Row;

use super::super::countdown::{count_in_this_test, RETRY_AFTER_S};
use super::*;
use crate::plugins::pty_op::busy::countdown::{self as wire, CountdownDecl};

pub(super) fn said(host: &FakeHost, event: &str) -> Vec<String> {
    host.logged.lock().unwrap().iter().filter(|(e, _)| e == event).map(|(_, l)| l.clone()).collect()
}

/// A pane on P1, which is out, told it moves to P2 and its notice's
/// minute gone: the next sweep starts the count.
fn counting_pane(tag: &str, sid: u64) -> (TestHome, FakeHost, ClaudecodePlugin, ScanResult) {
    count_in_this_test();
    let home = quota_home(tag);
    let host = FakeHost::new(home.join("state"));
    // the hook's record of the model, without which a pane takes no part
    fs::write(model_push_dir().join(format!("u-{sid}")), "opus-5-5\n/t/x.jsonl\nmedium\npids=1\nid=claude-opus-5-5\n").unwrap();
    let mut plugin = stranded_plugin(pane_on_p1(&home, &format!("u-{sid}")), sid);
    let mut result = scan_of(sid, CcActivity::AwaitingUser);
    sweep_after_notice(&mut plugin, &host, &mut result);
    (home, host, plugin, result)
}

/// The count over `sid` as if it started `ms` earlier.
pub(super) fn age(plugin: &mut ClaudecodePlugin, sid: u64, ms: u64) {
    let r = plugin.rules.counts.running.get_mut(&sid).expect("a count runs");
    r.started_ms -= ms;
    r.first_ms -= ms;
}

fn declared(sid: u64) -> Vec<CountdownDecl> {
    wire::take().into_iter().filter(|(s, _)| *s == sid).map(|(_, d)| d).collect()
}

#[test]
fn the_move_waits_for_the_count_and_is_made_when_it_runs_out() {
    let (_home, host, mut plugin, mut result) = counting_pane("cd-go", 81);
    assert!(host.submitted.lock().unwrap().is_empty(), "the count runs first");
    let shown = said(&host, "svc.switch.countdown.shown");
    assert_eq!(shown.len(), 1, "{:?}", host.logged.lock().unwrap());
    assert!(shown[0].starts_with("sid=81 row=A1 from=P1 to=P2 secs=5"), "{shown:?}");
    match declared(81).as_slice() {
        [CountdownDecl::Count(c)] => assert_eq!((c.row.as_str(), c.from.as_str(), c.to.as_str(), c.secs), ("A1", "P1", "P2", 5)),
        d => panic!("{d:?}"),
    }
    sweep(&mut plugin, &host, &mut result);
    assert!(host.submitted.lock().unwrap().is_empty(), "five seconds have not passed");
    assert!(said(&host, "svc.switch.countdown.withdrawn").is_empty(), "asked again: it runs on");

    age(&mut plugin, 81, 5_000);
    sweep(&mut plugin, &host, &mut result);
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "moved once the count ran out");
    assert_eq!(said(&host, "svc.switch.countdown.done"), vec!["sid=81 row=A1 from=P1 to=P2 pushed_s=0".to_string()]);
    assert_eq!(declared(81), vec![CountdownDecl::End(CountdownEnd::Done)]);

    // a cancel the core sent before it heard the count ran out
    wire::cancelled(81, CancelBy::Key);
    sweep(&mut plugin, &host, &mut result);
    assert_eq!(said(&host, "svc.switch.countdown.cancel_late"), vec!["sid=81 row=A1 by=key".to_string()]);
    assert!(said(&host, "svc.switch.countdown.cancelled").is_empty() && plugin.rules.counts.retry.is_empty(), "no retry: the move was made");
    result.new_mapping.insert(81, "P2@opus5.5".into());
    plugin.publish_looks(&host, &result);
    let late = marspot::ui::strings::t(marspot::ui::strings::Msg::CountdownTooLate);
    assert_eq!(host.pane_badges.lock().unwrap().last().cloned(), Some((81, format!("P2@opus5.5 · {late}"))));
}

#[test]
fn a_cancel_calls_the_move_off_and_holds_it_until_its_retry_judges_it_again() {
    let (home, host, mut plugin, mut result) = counting_pane("cd-cancel", 82);
    wire::cancelled(82, CancelBy::Key);
    sweep(&mut plugin, &host, &mut result);
    assert!(host.submitted.lock().unwrap().is_empty(), "cancelled: not moved");
    assert_eq!(said(&host, "svc.switch.countdown.cancelled"), vec!["sid=82 row=A1 by=key n=1".to_string()]);
    let scheduled = said(&host, "svc.switch.retry.scheduled");
    assert!(scheduled.len() == 1 && scheduled[0].starts_with("sid=82 row=A1 n=1 due="), "{scheduled:?}");
    assert!(said(&host, "quota.moving.cancelled").iter().any(|l| l.contains("why=cancelled")), "the session is told to carry on");
    assert!(fs::read_to_string(home.join("state").join("switch_retry.tsv")).unwrap().starts_with("82\tA1\t1\t2\t1\t"), "kept for a restart");

    // held: no new notice while the retry is not due
    let told = said(&host, "quota.moving.told").len();
    sweep_after_notice(&mut plugin, &host, &mut result);
    assert_eq!(said(&host, "quota.moving.told").len(), told, "no notice while a cancel holds it");
    assert!(host.submitted.lock().unwrap().is_empty());

    // due: judged again from this pass's readings, and told and counted again
    plugin.rules.counts.retry.get_mut(&(82, Row::A1)).unwrap().due = Some(rooms::unix_now() - 1);
    sweep_after_notice(&mut plugin, &host, &mut result);
    assert_eq!(said(&host, "svc.switch.retry.judged"), vec!["sid=82 row=A1 n=1 still=1".to_string()]);
    assert_eq!(said(&host, "quota.moving.told").len(), told + 1, "told again");
    assert_eq!(said(&host, "svc.switch.countdown.shown").len(), 2, "counted again");

    // a restart reads the table back
    let mut again = stranded_plugin(pane_on_p1(&home, "u-82"), 82);
    again.load_counts(&host);
    assert_eq!(again.rules.counts.retry[&(82, Row::A1)].n, 1);
}

#[test]
fn a_fourth_cancel_stops_automatic_moves_and_the_badge_says_so() {
    let (_home, host, mut plugin, mut result) = counting_pane("cd-stop", 83);
    for n in 1..=4u8 {
        assert!(plugin.rules.counts.running.contains_key(&83), "a count runs before cancel {n}");
        wire::cancelled(83, CancelBy::Click);
        sweep(&mut plugin, &host, &mut result);
        if n < 4 {
            plugin.rules.counts.retry.get_mut(&(83, Row::A1)).unwrap().due = Some(rooms::unix_now() - 1);
            sweep_after_notice(&mut plugin, &host, &mut result);
        }
    }
    let gave_up = said(&host, "svc.switch.retry.gave_up");
    assert_eq!(gave_up, vec!["sid=83 row=A1 n=4 from=P1 to=P2".to_string()]);
    assert!(plugin.rules.counts.stopped(83));
    sweep_after_notice(&mut plugin, &host, &mut result);
    assert!(host.submitted.lock().unwrap().is_empty() && !plugin.rules.counts.running.contains_key(&83), "stopped: no count, no move");

    result.new_mapping.insert(83, "P1@opus5.5".into());
    plugin.publish_looks(&host, &result);
    let stopped = marspot::ui::strings::t(marspot::ui::strings::Msg::SwitchStopped);
    let badge = host.pane_badges.lock().unwrap().last().cloned().expect("a badge");
    assert_eq!(badge, (83, format!("P1@opus5.5 · {stopped}")));

    // the person moving the pane ends the stop
    plugin.picked_by_hand(&host, 83, rooms::unix_now(), Some(2));
    assert!(!plugin.rules.counts.stopped(83));
}

#[test]
fn a_pick_cancels_the_count_without_counting_as_a_cancel() {
    let (_home, host, mut plugin, _result) = counting_pane("cd-pick", 84);
    declared(84);
    plugin.picked_by_hand(&host, 84, rooms::unix_now(), Some(1));
    assert_eq!(said(&host, "svc.switch.countdown.cancelled"), vec!["sid=84 row=A1 by=picked n=0".to_string()]);
    assert_eq!(declared(84), vec![CountdownDecl::End(CountdownEnd::Cancelled)]);
    assert!(plugin.rules.counts.retry.is_empty(), "no retry: the pick holds the pane");
}

#[test]
fn a_start_by_hand_cancels_the_count_without_counting_as_a_cancel() {
    let (_home, host, mut plugin, _result) = counting_pane("cd-hand", 85);
    let meta = plugin.last_meta[&85].clone();
    plugin.started_by_hand(&host, 85, meta.claude, rooms::unix_now(), 1, "shell");
    assert_eq!(said(&host, "svc.switch.countdown.cancelled"), vec!["sid=85 row=A1 by=started_by_hand n=0".to_string()]);
    assert!(plugin.rules.counts.running.is_empty() && plugin.rules.counts.retry.is_empty());
}

#[test]
fn a_count_the_core_never_drew_is_said() {
    let (_home, host, mut plugin, mut result) = counting_pane("cd-unseen", 86);
    age(&mut plugin, 86, 1_500);
    sweep(&mut plugin, &host, &mut result);
    assert_eq!(said(&host, "svc.switch.countdown.unseen"), vec!["sid=86 row=A1".to_string()]);
}

#[test]
fn a_count_the_core_drew_is_not_said_unseen() {
    let (_home, host, mut plugin, mut result) = counting_pane("cd-seen", 87);
    let started = plugin.rules.counts.running[&87].started_ms;
    wire::shown(87, started);
    sweep(&mut plugin, &host, &mut result);
    age(&mut plugin, 87, 1_500);
    sweep(&mut plugin, &host, &mut result);
    assert!(said(&host, "svc.switch.countdown.unseen").is_empty());
}

#[test]
fn a_count_no_longer_wanted_is_taken_back() {
    let (home, host, mut plugin, mut result) = counting_pane("cd-gone", 88);
    // no resting move takes the pane up once it is out of trouble
    marspot::settings::set_for_test(marspot::settings::Settings { cc_rebalance: marspot::settings::Rebalance::Off, ..Default::default() });
    // P1 answers again: the pane is out of trouble
    fs::write(
        usage_feed(&home),
        r#"{"generated_at": "2026-09-29T00:00:00+00:00", "accounts": [
           {"name":"A","email":"cd-gone1@example","status":"allowed","utilization_5h":0.0,"utilization_7d":0.1,"reset_5h":1,"reset_7d":4102444800},
           {"name":"B","email":"cd-gone2@example","status":"allowed","utilization_5h":0.0,"utilization_7d":0.2,"reset_5h":1,"reset_7d":4102444900}]}"#,
    )
    .unwrap();
    sweep(&mut plugin, &host, &mut result);
    assert_eq!(said(&host, "svc.switch.countdown.withdrawn"), vec!["sid=88 row=A1 why=not_needed".to_string()]);
    assert!(host.submitted.lock().unwrap().is_empty());
    assert_eq!(RETRY_AFTER_S, [180, 600, 1800]);
}
