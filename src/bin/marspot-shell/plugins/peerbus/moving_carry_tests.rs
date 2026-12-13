//! The goal a move carries, against a real worker, a real stand-in TUI
//! process and a stand-in daemon (see `moving_tests`).

use marspot_peer::json::{obj, Value};

use super::fake_daemon::{thread, Daemon};
use super::moving::{Ask, Held, MoveKind, Verdict};
use super::moving_tests::{bind_as, rig, tui, Rig, SID, T};

fn goal(objective: &str, status: &str) -> Value {
    obj([("threadId", Value::from(T)), ("objective", Value::from(objective)), ("status", Value::from(status))])
}

/// The old TUI ends and a new one binds in the pane, as after a switch.
fn moved(r: &mut Rig) {
    rebound(r, T);
}

fn rebound(r: &mut Rig, thread: &str) {
    let _ = r.tui.kill();
    let _ = r.tui.wait();
    let old = r.w.bindings.remove(&SID).unwrap();
    r.w.unbind(SID, old);
    let (home, cwd) = (r.home.clone(), r.cwd.clone());
    let (t, codex) = tui(&home, &cwd);
    r.tui = t;
    r.codex = codex;
    bind_as(&mut r.w, SID, thread, &home, &cwd, codex);
}

#[test]
fn an_active_goal_is_read_before_the_unsubscribe_and_set_in_the_new_home() {
    let mut r = rig();
    r.daemon.state.lock().unwrap().goals.push((T.into(), goal("ship the parser", "active")));
    assert!(matches!(r.verdict(), Verdict::Go { .. }));
    {
        let s = r.daemon.state.lock().unwrap();
        let at = |m: &str| s.asked.iter().position(|a| a == m).unwrap_or_else(|| panic!("{m} never asked: {:?}", s.asked));
        assert!(at("thread/goal/get") < at("thread/unsubscribe"), "{:?}", s.asked);
    }
    moved(&mut r);
    let s = r.daemon.state.lock().unwrap();
    assert_eq!(s.goals_set, [(T.to_string(), "ship the parser".to_string())]);
    let set = s.asked.iter().position(|a| a == "thread/goal/set").unwrap();
    let go_on = s.asked.iter().rposition(|a| a == "thread/queue/add").expect("the go-on sentence");
    assert!(set < go_on, "the goal is there before the session is told to go on: {:?}", s.asked);
}

#[test]
fn a_goal_that_is_not_active_stays_behind() {
    for status in ["paused", "complete", "budgetLimited"] {
        let mut r = rig();
        r.daemon.state.lock().unwrap().goals.push((T.into(), goal("ship the parser", status)));
        assert!(matches!(r.verdict(), Verdict::Go { .. }), "{status}");
        moved(&mut r);
        let s = r.daemon.state.lock().unwrap();
        assert!(s.goals_set.is_empty(), "{status}: {:?}", s.goals_set);
        assert_eq!(s.asked.iter().filter(|a| *a == "thread/queue/add").count(), 1, "{status}: still told to go on");
    }
}

#[test]
fn no_goal_sets_none() {
    let mut r = rig();
    assert!(matches!(r.verdict(), Verdict::Go { .. }));
    moved(&mut r);
    assert!(r.daemon.state.lock().unwrap().goals_set.is_empty());
}

#[test]
fn a_timed_switch_reports_an_interrupted_turn_to_the_same_thread_once() {
    let mut r = rig();
    r.daemon.state.lock().unwrap().turns.push((T.into(), "missed-start".into()));
    assert!(matches!(r.verdict_of(true), Verdict::Go { .. }));
    moved(&mut r);
    r.w.moved_in(SID, r.codex);
    let s = r.daemon.state.lock().unwrap();
    assert_eq!(s.inputs.len(), 1);
    assert!(s.inputs[0].contains("已中断"));
}

#[test]
fn a_resume_prompt_error_stays_unconfirmed_on_the_bound_thread_without_a_retry() {
    let mut r = rig();
    assert!(matches!(r.verdict(), Verdict::Go { .. }));
    r.daemon.state.lock().unwrap().refused.push("thread/queue/add");
    moved(&mut r);
    r.w.publish();
    let views = super::threads();
    let view = &views[&SID];
    assert_eq!((view.codex, view.thread.as_str()), (r.codex, T));
    assert!(view.resume_unconfirmed_until.is_some());
    r.w.moved_in(SID, r.codex);
    assert_eq!(r.daemon.asked("thread/queue/add"), 1, "an error may be a lost acknowledgement");
}

#[test]
fn another_thread_in_the_same_pane_never_receives_the_old_task_or_goal() {
    let mut r = rig();
    r.daemon.state.lock().unwrap().goals.push((T.into(), goal("original task", "active")));
    assert!(matches!(r.verdict(), Verdict::Go { .. }));
    rebound(&mut r, "01a133f4-0000-7331-9630-9c40ff4b467f");
    let s = r.daemon.state.lock().unwrap();
    assert!(s.goals_set.is_empty());
    assert!(s.inputs.is_empty());
}

#[test]
fn an_idle_timed_move_keeps_the_wait_for_the_user() {
    let mut r = rig();
    assert!(matches!(r.verdict_of(true), Verdict::Go { .. }));
    moved(&mut r);
    let s = r.daemon.state.lock().unwrap();
    assert!(s.interrupted.is_empty());
    assert!(!s.inputs[0].contains("已中断"));
    assert_eq!(s.inputs[0], crate::plugins::handoff::after_quota_warning(None));
}

#[test]
fn manual_switch_only_continues_interrupted_work_on_the_ready_target() {
    for is_active in [false, true] {
        let mut r = rig();
        let target = r.root.join("new");
        std::fs::create_dir(&target).unwrap();
        let daemon = Daemon::start(&target);
        daemon.state.lock().unwrap().threads.push((T.into(), thread(&r.cwd, None, "idle")));
        if is_active {
            let mut old = r.daemon.state.lock().unwrap();
            old.threads[0].1 = thread(&r.cwd, None, "active");
            old.turns.push((T.into(), "missed-start".into()));
        }
        assert!(matches!(r.verdict_for(MoveKind::Manual { target: target.clone() }), Verdict::Go { .. }));
        assert_eq!(r.daemon.asked("turn/interrupt"), usize::from(is_active));
        assert_eq!(r.daemon.asked("thread/queue/add"), 0);
        let old_codex = r.codex;
        moved(&mut r);
        assert_eq!(r.daemon.asked("thread/queue/add"), 0, "a replacement in the old account cannot get the prompt");
        let old = r.w.bindings.remove(&SID).unwrap();
        r.w.unbind(SID, old);
        let (target_tui, target_codex) = tui(&target, &r.cwd);
        // Own the test TUI with the rig so it is cleaned up even if an assertion fails.
        r.tui.kill().unwrap();
        r.tui.wait().unwrap();
        r.tui = target_tui;
        bind_as(&mut r.w, SID, T, &target, &r.cwd, target_codex);
        assert_eq!(daemon.asked("thread/queue/add"), 0, "restore the composer's draft first");
        r.w.on_move(Ask::Ready { sid: SID, codex: old_codex, effort: Some("high".into()) });
        r.w.on_move(Ask::Ready { sid: SID, codex: old_codex, effort: Some("high".into()) });
        r.w.moved_in(SID, target_codex);
        assert_eq!(daemon.asked("thread/settings/update"), 1);
        assert_eq!(daemon.asked("thread/queue/add"), usize::from(is_active));
    }
}

#[test]
fn manual_switch_keeps_old_queued_input_without_interrupting_the_turn() {
    let mut r = rig();
    let target = r.root.join("new");
    std::fs::create_dir(&target).unwrap();
    {
        let mut old = r.daemon.state.lock().unwrap();
        old.threads[0].1 = thread(&r.cwd, None, "active");
        old.turns.push((T.into(), "still-running".into()));
    }
    let sql = format!("create table queued_items (thread_id text); insert into queued_items values ('{T}');");
    let db = r.home.join("queue_1.sqlite");
    assert!(std::process::Command::new("/usr/bin/sqlite3").arg(db).arg(sql).status().unwrap().success());
    assert_eq!(r.verdict_for(MoveKind::Manual { target }), Verdict::Held(Held::Queued));
    assert_eq!(r.daemon.asked("turn/interrupt"), 0);
}

#[test]
fn manual_switch_recovers_a_usage_refused_turn_without_interrupting_it_again() {
    let mut r = rig();
    let target = r.root.join("new");
    std::fs::create_dir(&target).unwrap();
    r.daemon.state.lock().unwrap().threads[0].1 = thread(&r.cwd, None, "systemError");
    assert_eq!(r.verdict_for(MoveKind::Manual { target: target.clone() }), Verdict::Held(Held::Unknown));
    let turn = marspot_peer::json::parse(r#"{"id":"last","status":"failed","error":{"codexErrorInfo":"usageLimitExceeded"}}"#).unwrap();
    r.daemon.state.lock().unwrap().read_turns.push((T.into(), Value::Arr(vec![turn])));
    assert!(matches!(r.verdict_for(MoveKind::Manual { target }), Verdict::Go { .. }));
    assert_eq!(r.daemon.asked("turn/interrupt"), 0);
}
