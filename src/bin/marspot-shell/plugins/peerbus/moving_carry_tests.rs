//! The goal a move carries, against a real worker, a real stand-in TUI
//! process and a stand-in daemon (see `moving_tests`).

use marspot_peer::json::{obj, Value};

use super::moving::Verdict;
use super::moving_tests::{bind, rig, tui, Rig, SID, T};

fn goal(objective: &str, status: &str) -> Value {
    obj([("threadId", Value::from(T)), ("objective", Value::from(objective)), ("status", Value::from(status))])
}

/// The old TUI ends and a new one binds in the pane, as after a switch.
fn moved(r: &mut Rig) {
    let _ = r.tui.kill();
    let _ = r.tui.wait();
    let old = r.w.bindings.remove(&SID).unwrap();
    r.w.unbind(SID, old);
    let (home, cwd) = (r.home.clone(), r.cwd.clone());
    let (t, codex) = tui(&home, &cwd);
    r.tui = t;
    r.codex = codex;
    bind(&mut r.w, &home, &cwd, codex);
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
