//! The `interrupted` detail, and each interrupted move paired with what
//! its pane ran at its next turn end.

use super::*;

const NOW: i64 = 1_795_716_000;

fn ev(at: i64, sid: u64, kind: &str, detail: &str) -> Event {
    Event { at, sid, kind: kind.into(), profile: Some(2), class: "plain".into(), detail: detail.into() }
}

fn boundary(tasks: u32, oldest: &str) -> String {
    format!("holds=tasks tasks={tasks} oldest_s={oldest} helpers=0 child=0 timer=0 user=0 focus=0 tokens=-")
}

#[test]
fn alloc_interrupted_detail_only_while_tasks_run() {
    let open = |tasks: usize, shells: usize, oldest_s: Option<i64>, agent_tokens: Option<u64>| Open { tasks, shells, agents: tasks - shells, agent_tokens, oldest_s, prompt_at: None };
    assert_eq!(detail(Some(open(2, 2, Some(340), None)), "plan").as_deref(), Some("tasks=2 oldest_s=340 why=plan shells=2 agents=0 agent_tokens=-"));
    let ended = "tasks=3 oldest_s=90 why=lapse-inflight shells=1 agents=2 agent_tokens=81000";
    assert_eq!(detail(Some(open(3, 1, Some(90), Some(81_000))), "lapse-inflight").as_deref(), Some(ended));
    assert_eq!(detail(Some(open(0, 0, None, None)), "plan"), None, "nothing ran");
    assert_eq!(detail(None, "out"), None, "the scan did not list the pane");
}

/// Pane 41 is moved at NOW with tasks running.  Its next turn end, 300 s
/// later, has a task 120 s old: it started 180 s after the move.  The
/// boundary rows of another pane and the pane's later rows are not it.
#[test]
fn alloc_interrupted_again_reads_the_next_boundary_of_the_pane() {
    let events = [
        ev(NOW - 60, 41, "boundary", &boundary(2, "400")),
        ev(NOW, 41, KIND, "tasks=2 oldest_s=460 why=plan"),
        ev(NOW + 100, 52, "boundary", &boundary(1, "10")),
        ev(NOW + 300, 41, "boundary", &boundary(1, "120")),
        ev(NOW + 900, 41, "boundary", &boundary(0, "-")),
    ];
    assert_eq!(again(&events), [Again { sid: 41, at: NOW, boundary_at: Some(NOW + 300), after_s: Some(180) }]);
}

/// No task at the next turn end, or only one older than the move, is
/// no task started again; a pane moved again before any turn end has
/// no row for its first move.
#[test]
fn alloc_interrupted_again_none_started_and_no_row_yet() {
    let events = [
        ev(NOW, 41, KIND, "tasks=1 oldest_s=60 why=out"),
        ev(NOW + 50, 41, "boundary", &boundary(0, "-")),
        ev(NOW, 42, KIND, "tasks=1 oldest_s=60 why=out"),
        ev(NOW + 50, 42, "boundary", &boundary(1, "70")),
        ev(NOW + 10, 43, KIND, "tasks=3 oldest_s=900 why=leave_early"),
        ev(NOW + 20, 43, KIND, "tasks=1 oldest_s=5 why=badge"),
    ];
    let got = again(&events);
    assert_eq!(got[0], Again { sid: 41, at: NOW, boundary_at: Some(NOW + 50), after_s: None });
    assert_eq!(got[1], Again { sid: 42, at: NOW, boundary_at: Some(NOW + 50), after_s: None }, "the task is older than the move");
    assert_eq!(got[2..], [Again { sid: 43, at: NOW + 10, boundary_at: None, after_s: None }, Again { sid: 43, at: NOW + 20, boundary_at: None, after_s: None }]);
}
