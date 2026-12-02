use marspot_term::id_hash::IdSet;
use std::path::PathBuf;
use std::sync::Arc;

use marspot_peer::control::AgentKind;

use super::lost::{self, KEEP_MS, Lost, Why};
use super::pending::{GIVE_UP_MS, Notice, TRIES};
use super::table::{Event, Helper, Table};
use super::tests::{feed, shared_at, started, temp};
use super::tests_review::panes;
use super::work::{self, Job};
use super::{Shared, records, timers};

fn loss(parent: u64, noted_ms: u64) -> Lost {
    Lost {
        parent,
        name: "proj#4113".into(),
        agent: AgentKind::Codex,
        title: "fix the\tlexer".into(),
        result: PathBuf::from("/x/7/result.md"),
        why: Why::MachineRestart,
        lost_ms: 1_000,
        noted_ms,
        class: Some(marspot_peer::envelope::Mode::Prompting),
    }
}

fn lines(s: &Shared, word: &str) -> usize {
    let log = std::fs::read_to_string(&s.log).unwrap_or_default();
    log.lines().filter(|l| l.split('\t').nth(3) == Some(word)).count()
}

#[test]
fn helpers_a_loss_reads_back_from_its_line_and_rides_a_rotation() {
    for ev in [Event::Lost(Box::new(loss(3, 5))), Event::LostTold { how: "delivered".into() }] {
        let l = records::line(9, 8, 7, &ev);
        assert_eq!(records::parse(&l), Some((8, 7, ev.clone())), "{l}");
    }
    let dir = temp("lostrot");
    let (s, _rx) = shared_at(&dir);
    s.record(7, Event::Lost(Box::new(loss(3, 5))));
    let before = s.table();
    // the next write rotates: the new file still holds the loss
    records::append(&s.log, 1, &before, 8, records::now_ms(), &Event::TurnBegan);
    assert_eq!(records::replay(&s.log, &|_| None).unwrap().table.lost, before.lost);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn helpers_losses_past_the_cap_drop_the_first_seen() {
    let mut t = Table::default();
    for sid in 0..=lost::CAP as u64 {
        t.apply(sid, sid, &Event::Lost(Box::new(loss(3, 100 + sid))));
    }
    assert_eq!(t.lost.len(), lost::CAP);
    assert!(!t.lost.contains_key(&0) && t.lost.contains_key(&(lost::CAP as u64)));
    t.apply(5, 0, &Event::LostTold { how: "delivered".into() });
    assert!(!t.lost.contains_key(&5));
}

#[test]
fn helpers_a_loss_says_which_helper_why_and_when() {
    let h = Helper::new(7, started(3, "claude", AgentKind::Codex), 5_000);
    assert_eq!(lost::at_start(&h, Some(9_000), 20_000), (Why::MachineRestart, 9_000), "booted after it started");
    assert_eq!(lost::at_start(&h, Some(4_000), 20_000), (Why::SessionEnded, 20_000));
    assert_eq!(lost::at_start(&h, None, 20_000), (Why::SessionEnded, 20_000));
    let l = Lost { lost_ms: 1_764_374_400_000, title: "fix the lexer".into(), ..loss(3, 0) };
    let t = lost::text(&l, Some("half done"));
    assert!(t.starts_with("[marspot helper notice] Helper \"proj#4113\" (codex, \"fix the lexer\") is gone: the machine restarted at 2025-11-29T00:00:00+00:00"), "{t}");
    assert!(t.contains("half done") && t.contains("HelperStart") && t.ends_with(marspot_peer::notice::TRAILER), "{t}");
    let t = lost::text(&Lost { why: Why::NoAgent, ..l }, None);
    assert!(t.contains("was closed at 2025-11-29T00:00:00+00:00: your pane had had no agent for 10 minutes") && t.contains("no result"), "{t}");
}

/// A helper gone when the shell starts is written down as lost once,
/// with its directory kept, and its notice is queued at this start and
/// at the next one, which finds the loss in the log alone.
#[test]
fn helpers_a_helper_gone_at_a_start_is_lost_once_and_told_after_the_next_start_too() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let dir = temp("lostrestart");
    let (s, rx) = shared_at(&dir);
    feed(&s, 1, vec![Event::started(started(10, "claude", AgentKind::Codex)), Event::TaskDelivered]);
    feed(&s, 2, vec![Event::started(started(10, "shell", AgentKind::Codex)), Event::TaskDelivered]);
    std::fs::create_dir_all(s.dir_of(1)).unwrap();
    std::fs::write(s.result_path(1), "half").unwrap();
    super::rebuild::rebuild(&s, IdSet::default);
    let t = s.table();
    assert!(t.map.is_empty());
    assert_eq!(t.lost.keys().copied().collect::<Vec<_>>(), vec![1], "a helper the shell started has nobody to tell");
    assert_eq!((t.lost[&1].parent, t.lost[&1].result.clone()), (10, s.result_path(1)));
    assert!(rx.try_iter().any(|j| matches!(j, Job::TellLost { sid: 1 })));
    assert!(s.result_path(1).exists(), "its result goes with the notice");
    let (again, rx2) = shared_at(&dir);
    super::rebuild::rebuild(&again, IdSet::default);
    assert!(rx2.try_iter().any(|j| matches!(j, Job::TellLost { sid: 1 })), "the next start tells it too");
    assert_eq!(lines(&again, "lost"), 1);
    lost::done(&again, 1, "delivered");
    let (third, rx3) = shared_at(&dir);
    super::rebuild::rebuild(&third, IdSet::default);
    assert!(third.table().lost.is_empty() && !rx3.try_iter().any(|j| matches!(j, Job::TellLost { .. })), "told once");
    assert!(!s.dir_of(1).exists(), "its directory went once it was told");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A lost helper's notice waits for an agent however often it is
/// refused and past the half hour, and goes when its parent pane does.
#[test]
fn helpers_a_lost_notice_waits_for_an_agent_until_its_pane_is_closed() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let dir = temp("lostwait");
    let (s, _rx) = shared_at(&dir);
    let t0 = records::now_ms();
    s.record(1, Event::Lost(Box::new(loss(10, t0))));
    let parent_dir = marspot_term::session_registry::session_dir(10);
    std::fs::create_dir_all(&parent_dir).unwrap();
    let n = Notice { parent: 10, body: "x".into(), keep_until: Some(t0 + KEEP_MS), ..Notice::default() };
    let mut gone = panes(&[(10, 0)]);
    gone.sessions[0].live = false;
    // refused by a shell, by a session coming back, and with no entry
    work::not_delivered(&s, 1, Notice { tries: TRIES + 3, ..n.clone() }, "has no inbox", &panes(&[(10, 0)]), t0);
    for obs in [gone, panes(&[(11, 55)])] {
        let n = s.lock().undelivered.take(1).expect("kept");
        work::not_delivered(&s, 1, n, "no pane is named \"proj#10\"", &obs, t0 + GIVE_UP_MS);
    }
    assert!(s.lock().undelivered.holds(1));
    assert_eq!(s.lock().undelivered.next_give_up_ms(), Some(t0 + KEEP_MS));
    std::fs::remove_dir_all(&parent_dir).unwrap();
    let n = s.lock().undelivered.take(1).unwrap();
    work::not_delivered(&s, 1, n, "no pane is named \"proj#10\"", &panes(&[(11, 55)]), t0 + GIVE_UP_MS);
    assert!(!s.lock().undelivered.holds(1) && s.table().lost.is_empty());
    assert!(std::fs::read_to_string(&s.log).unwrap().contains("lost_told\thow=given_up"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A parent with no agent for ten minutes loses the helper an agent
/// started: closed, written down as lost, its notice kept for the
/// parent's next agent with the result the close left in place, and
/// still true once delivered and the directory gone.
#[test]
fn helpers_a_parent_with_no_agent_loses_its_helper_with_a_notice_kept() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let dir = temp("lostnoagent");
    let (s, _rx) = shared_at(&dir);
    // no session of either anywhere: the close finds the helper gone
    let (parent, sid) = (u64::MAX - 20, u64::MAX - 21);
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(parent)).unwrap();
    feed(&s, sid, vec![Event::started(started(parent, "claude", AgentKind::Codex)), Event::TaskDelivered]);
    std::fs::create_dir_all(s.dir_of(sid)).unwrap();
    std::fs::write(s.result_path(sid), "found 3 of 4").unwrap();
    let now = records::now_ms();
    s.lock().no_agent.insert(parent, now - 11 * 60_000);
    let jobs = timers::due_jobs(&s, s.epoch(), now, |_| true);
    assert!(matches!(jobs.as_slice(), [Job::Lose { sid: x }] if *x == sid), "{:?}", jobs.iter().map(Job::name).collect::<Vec<_>>());
    lost::lose(&Arc::clone(&s), sid);
    let t = s.table();
    assert!(t.map.is_empty());
    assert_eq!(t.lost[&sid].why, Why::NoAgent);
    assert!(s.result_path(sid).exists(), "the sweep after the close keeps a lost helper's result");
    let n = s.lock().undelivered.take(sid).expect("kept for the next agent");
    assert!(n.keep_until.is_some() && n.body.contains("no agent for 10 minutes") && n.body.contains("found 3 of 4"), "{}", n.body);
    lost::delivered(&s, sid, true);
    assert!(!s.dir_of(sid).exists() && s.table().lost.is_empty(), "its directory went with the delivery");
    assert!(!n.body.contains(&s.result_path(sid).display().to_string()), "no path to a file that is gone: {}", n.body);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The result file goes once the loss is told, so the notice carries
/// the text itself, even of a result that reached the parent before.
#[test]
fn helpers_a_loss_pastes_its_result_and_names_no_file() {
    let t = lost::text(&loss(3, 0), Some("done 41"));
    assert!(t.contains("done 41") && !t.contains("/x/7/result.md"), "{t}");
}

/// A parent pane with a session directory, at `noted_ms` of the loss of
/// helper `sid`, written down.
fn lost_under(s: &Shared, sid: u64, parent: u64, noted_ms: u64) {
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(parent)).unwrap();
    s.record(sid, Event::Lost(Box::new(loss(parent, noted_ms))));
}

/// An ordinary notice of the helper held for its parent makes way for
/// the loss, which carries the result; a loss held already is kept.
#[test]
fn helpers_a_loss_replaces_an_ordinary_notice_held_for_the_helper() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let dir = temp("lostheld");
    let (s, _rx) = shared_at(&dir);
    let parent = u64::MAX - 30;
    lost_under(&s, 1, parent, records::now_ms());
    s.lock().undelivered.keep(1, Notice { parent, body: "ordinary result".into(), tries: 2, ..Notice::default() });
    lost::tell(&s, 1);
    let held = s.lock().undelivered.get(1).cloned().expect("kept for the next agent");
    assert!(held.keep_until.is_some() && held.body.contains("is gone"), "{}", held.body);
    s.lock().undelivered.keep(1, Notice { body: "first loss".into(), ..held });
    lost::tell(&s, 1);
    assert_eq!(s.lock().undelivered.get(1).map(|n| n.body.clone()), Some("first loss".into()), "not sent twice");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A close that fails leaves the helper a helper and tells nothing; its
/// retry is a loss again, which tells once the close goes.
#[test]
fn helpers_a_loss_is_told_only_once_its_close_went() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let dir = temp("lostclose");
    let (s, _rx) = shared_at(&dir);
    let (parent, sid) = (u64::MAX - 40, u64::MAX - 41);
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(parent)).unwrap();
    feed(&s, sid, vec![Event::started(started(parent, "claude", AgentKind::Codex)), Event::TaskDelivered]);
    // put away: a close that fails then may leave the helper running
    s.park();
    lost::lose(&s, sid);
    assert!(s.table().map.contains_key(&sid) && s.table().lost.is_empty() && !s.lock().undelivered.holds(sid));
    let (tx, _rx2) = marspot_chan::sync_channel(64);
    s.arm(tx);
    let jobs = timers::due_jobs(&s, s.epoch(), records::now_ms(), |_| false);
    assert!(matches!(jobs.as_slice(), [Job::Lose { sid: x }] if *x == sid), "{:?}", jobs.iter().map(Job::name).collect::<Vec<_>>());
    lost::lose(&s, sid);
    assert!(s.table().map.is_empty() && s.table().lost.contains_key(&sid) && s.lock().undelivered.holds(sid));
    assert!(!s.lock().losing.contains(&sid));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Past the cap a new notice puts out one of its own kind: an ordinary
/// one the most tried ordinary one, a loss the loss given up soonest.
#[test]
fn helpers_a_loss_notice_never_makes_way_for_an_ordinary_one() {
    let mut u = super::pending::Undelivered::default();
    let n = |tries: u32, keep: Option<u64>| Notice { parent: 3, tries, keep_until: keep, ..Notice::default() };
    for sid in 0..super::pending::CAP as u64 {
        assert!(u.keep(sid, n(1, Some(1_000 + sid))));
        assert!(u.keep(100 + sid, n(1 + (sid == 7) as u32, None)));
    }
    let (_, out) = u.keep_evicting(500, n(1, None));
    assert_eq!(out.map(|o| o.0), Some(107), "the most tried ordinary one");
    let (_, out) = u.keep_evicting(600, n(1, Some(9_000)));
    assert_eq!(out.map(|o| o.0), Some(0), "the loss given up soonest");
    let (kept, out) = u.keep_evicting(700, n(1, Some(10)));
    assert!(!kept && out.map(|o| o.0) == Some(700) && !u.holds(700), "a loss given up sooner than every one held is the one put out");
    assert!((1..super::pending::CAP as u64).all(|sid| u.holds(sid)));
}

/// A loss past its day is written down as expired when another notice
/// is delivered or given up, not only at a start; its held notice goes.
#[test]
fn helpers_a_loss_past_its_day_expires_at_a_delivery() {
    let _state = marspot_term::test_env::sandbox_state_dir();
    let dir = temp("lostexpire");
    let (s, _rx) = shared_at(&dir);
    let now = records::now_ms();
    lost_under(&s, 1, u64::MAX - 50, now - KEEP_MS - 1);
    lost_under(&s, 2, u64::MAX - 50, now);
    s.lock().undelivered.keep(1, Notice { parent: u64::MAX - 50, keep_until: Some(now - 1), ..Notice::default() });
    lost::delivered(&s, 9, false);
    assert_eq!(s.table().lost.keys().copied().collect::<Vec<_>>(), vec![2]);
    assert!(!s.lock().undelivered.holds(1));
    assert_eq!(lines(&s, "lost_told"), 1);
    lost::done(&s, 2, "given_up");
    assert!(s.table().lost.is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[path = "tests_lost_l3.rs"]
mod l3;
