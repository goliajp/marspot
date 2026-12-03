//! A helper's budget given more time, the reminder before it ends, and
//! a resume that names the helper it follows.

use marspot_term::id_hash::{IdMap, IdSet};

use marspot_peer::control::{AgentKind, ErrorCode, Resume as Asked};

use super::budget::lead_ms;
use super::extend::may_extend;
use super::resume::{self, Choice};
use super::table::{Event, Helper, Started};
use super::tests::{feed, shared_at, started, temp};
use super::work::Job;
use super::{launch, records, timers};
use crate::plugins::handoff::launch_line::Resume;

/// Helper `sid` of `agent` in `/w`, from pane `pane` named `label`.
fn in_w(agent: AgentKind, pane: &str, label: &str) -> Started {
    Started { cwd: Some("/w".into()), pane: pane.into(), label: label.into(), ..started(10, "claude", agent) }
}

#[test]
fn helpers_extend_past_the_cap_is_refused() {
    let mut h = Helper::new(1, started(10, "claude", AgentKind::Codex), 0);
    assert!(may_extend(&h, "proj#h", Some(10), "proj#p", 330).is_ok(), "30 and 330 make 360");
    let r = may_extend(&h, "proj#h", Some(10), "proj#p", 331).unwrap_err();
    assert_eq!(r.code, ErrorCode::BadRequest);
    assert!(r.message.contains("360 minutes in all") && r.message.contains("has 30") && r.message.contains("at most 330 more"), "{}", r.message);
    let mut t = super::table::Table::default();
    t.apply(1, 0, &Event::started(started(10, "claude", AgentKind::Codex)));
    t.apply(1, 1_000, &Event::TaskDelivered);
    t.apply(1, 2_000, &Event::Extended { minutes: 300 });
    h = t.map[&1].clone();
    assert_eq!((h.budget_min(), h.deadline_ms()), (330, Some(1_000 + 330 * 60_000)), "the end moves with it");
    let r = may_extend(&h, "proj#h", None, "proj#p", 31).unwrap_err();
    assert!(r.message.contains("has 330") && r.message.contains("at most 30 more"), "{}", r.message);
}

#[test]
fn helpers_extend_from_another_pane_is_refused() {
    let h = Helper::new(1, started(10, "claude", AgentKind::Claude), 0);
    let r = may_extend(&h, "proj#h", Some(11), "proj#p", 10).unwrap_err();
    assert_eq!(r.code, ErrorCode::Disabled);
    assert!(r.message.contains("only proj#p, the pane that started proj#h, may extend it"), "{}", r.message);
    assert!(may_extend(&h, "proj#h", Some(10), "proj#p", 10).is_ok(), "the pane that started it");
    assert!(may_extend(&h, "proj#h", None, "proj#p", 10).is_ok(), "a person from outside the panes");
}

/// Two helpers in one directory, each resumed by its name, go on with
/// their own conversation, on the account it was on; what was kept of
/// them outlives a restart.
#[test]
fn helpers_two_in_one_directory_resume_by_name_each_their_own() {
    let dir = temp("resume-named");
    let (s, _rx) = shared_at(&dir);
    feed(&s, 1, vec![Event::started(in_w(AgentKind::Codex, "proj#a1", "design-a")), Event::TaskDelivered, Event::OwnConv("c-1".into())]);
    feed(&s, 2, vec![Event::started(in_w(AgentKind::Codex, "proj#b2", "design-b")), Event::TaskDelivered, Event::OwnConv("c-2".into())]);
    feed(&s, 1, vec![Event::Stopped { exited: false }]);
    feed(&s, 2, vec![Event::AccountChanged("P5".into()), Event::Stopped { exited: false }]);
    let t = s.table();
    assert_eq!(t.past.len(), 2);
    let conv = |want: &str| match resume::choose(&t, AgentKind::Codex, "/elsewhere", &Asked::From(want.into())).unwrap() {
        Choice::Conv { id, cwd, account, .. } => (id, cwd, account),
        other => panic!("{other:?}"),
    };
    assert_eq!(conv("design-a"), ("c-1".into(), Some("/w".into()), Some("P2".into())));
    assert_eq!(conv("proj#b2"), ("c-2".into(), Some("/w".into()), Some("P5".into())));
    assert_eq!(conv("c-2").0, "c-2", "by its conversation id");
    assert_eq!(conv("0b9e-77").0, "0b9e-77", "a conversation no helper had is taken as it is");
    let r = resume::choose(&t, AgentKind::Codex, "/w", &Asked::From("proj#zz".into())).unwrap_err();
    assert!(r.message.contains("no codex helper named proj#zz"), "{}", r.message);
    // each script goes on with its own
    let acct = launch::test_account("/Users/x/.codex-profile-2");
    let task = dir.join("task.md");
    for (want, id) in [("design-a", "c-1"), ("design-b", "c-2")] {
        let choice = resume::choose(&t, AgentKind::Codex, "/w", &Asked::From(want.into())).unwrap();
        let (how, note) = resume::launch_of(Some(&choice), AgentKind::Codex, "/w", || panic!("not looked at"));
        assert_eq!((how, note), (Resume::Id(id), None));
        let line = launch::run_script(AgentKind::Codex, &acct, Some("gpt-5"), &[], how, &task).unwrap();
        assert!(line.contains(&format!(" resume {id} ")), "{line}");
    }
    assert_eq!(records::replay(&s.log, &|_| None).unwrap().table.past, t.past, "the log says the same");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A bare resume with two helpers of the agent in the directory names
/// both and goes with neither; with one, it is that one's.
#[test]
fn helpers_bare_resume_with_two_candidates_refuses_and_lists_both() {
    let dir = temp("resume-bare");
    let (s, _rx) = shared_at(&dir);
    feed(&s, 1, vec![Event::started(in_w(AgentKind::Claude, "proj#a1", "design-a")), Event::OwnConv("u-1".into()), Event::Stopped { exited: false }]);
    let one = resume::choose(&s.table(), AgentKind::Claude, "/w", &Asked::Last).unwrap();
    assert!(matches!(one, Choice::Conv { ref id, .. } if id == "u-1"), "{one:?}");
    assert_eq!(resume::choose(&s.table(), AgentKind::Codex, "/w", &Asked::Last).unwrap(), Choice::Newest, "no codex helper there");
    feed(&s, 2, vec![Event::started(in_w(AgentKind::Claude, "proj#b2", "")), Event::OwnConv("u-2".into())]);
    let r = resume::choose(&s.table(), AgentKind::Claude, "/w", &Asked::Last).unwrap_err();
    assert_eq!(r.code, ErrorCode::BadRequest);
    for part in ["2 claude helpers worked in /w", "proj#a1 \"design-a\" (conversation u-1, last active", "proj#b2 (conversation u-2, still running)"] {
        assert!(r.message.contains(part), "{part}: {}", r.message);
    }
    let r = resume::choose(&s.table(), AgentKind::Claude, "/w", &Asked::From("proj#b2".into())).unwrap_err();
    assert!(r.message.contains("still running"), "a running one is not taken over: {}", r.message);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The reminder comes due once at its time, however often the worker
/// looks; an extension arms it for the new end.
#[test]
fn helpers_reminder_is_sent_exactly_once() {
    let dir = temp("remind-once");
    let (s, rx) = shared_at(&dir);
    let now = records::now_ms();
    let delivered = now - 26 * 60_000;
    s.record(1, Event::Carried(Box::new(Helper { delivered_ms: Some(delivered), ..Helper::new(1, started(10, "claude", AgentKind::Gemini), delivered) })));
    let end = delivered + 30 * 60_000;
    assert_eq!(timers::next_ms(&s.table(), &IdSet::default(), &IdMap::default(), &IdMap::default(), now), Some(end - 5 * 60_000), "the reminder is the next thing due");
    let reminds = |at| timers::due_jobs(&s, s.epoch(), at, |_| false).into_iter().filter(|j| matches!(j, Job::Remind { sid: 1 })).count();
    assert_eq!(reminds(now), 1);
    for _ in 0..3 {
        assert_eq!(reminds(now + 1_000), 0, "once");
    }
    assert_eq!(s.table().map[&1].reminded_for, Some(end));
    assert_eq!(timers::next_ms(&s.table(), &IdSet::default(), &IdMap::default(), &IdMap::default(), now), Some(end), "only the budget is left");
    assert_eq!(records::replay(&s.log, &|_| None).unwrap().table.map[&1].reminded_for, Some(end), "and after a restart");
    s.record(1, Event::Extended { minutes: 30 });
    assert_eq!(reminds(now), 0, "the new end is far off");
    assert_eq!(reminds(end + 30 * 60_000 - 4 * 60_000), 1, "armed for the new end");
    assert!(rx.try_recv().is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 10 minutes before the end of a long budget, a sixth of a shorter
/// one, never under 3 minutes.
#[test]
fn helpers_reminder_for_a_short_budget_is_at_least_three_minutes_before() {
    assert_eq!([360, 60, 30, 18, 10, 5, 1].map(|m| lead_ms(m) / 60_000), [10, 10, 5, 3, 3, 3, 3]);
    let mut h = Helper::new(1, Started { budget_min: 5, ..started(10, "claude", AgentKind::Kimi) }, 0);
    h.delivered_ms = Some(0);
    let end = h.deadline_ms().unwrap();
    assert!(end - h.reminder_ms().unwrap() >= 3 * 60_000);
    assert_eq!(super::remind::due(&h, 2 * 60_000), Some(end));
    assert_eq!(super::remind::due(&h, end), None, "past the end the stop says it");
}

#[test]
fn helpers_new_facts_read_back_from_their_lines() {
    let past = super::past::Past { agent: AgentKind::Kimi, cwd: "/w x".into(), pane: "p#1".into(), label: "l\tm".into(), conv: "k-1".into(), account: "P3".into(), last_ms: 9 };
    let mut h = Helper::new(4, in_w(AgentKind::Codex, "proj#a1", "design-a"), 5);
    (h.extra_min, h.own_conv, h.reminded_for) = (60, Some("c-9".into()), Some(77));
    for ev in [Event::Extended { minutes: 45 }, Event::OwnConv("c-1".into()), Event::Reminded { end_ms: 1_234 }, Event::Past(Box::new(past)), Event::started(in_w(AgentKind::Codex, "proj#a1", "x")), Event::Carried(Box::new(h))] {
        let line = records::line(1, 2, 4, &ev);
        assert_eq!(records::parse(&line), Some((2, 4, ev)), "{line}");
    }
}
