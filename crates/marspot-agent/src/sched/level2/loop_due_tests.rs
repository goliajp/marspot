//! A closed-loop day driven every two seconds and only at its readings
//! and `due`: the readings of the shell-driven week (five minutes apart,
//! and again after a refusal) are the events, and between two of them
//! only the clock moves the planner's input.

use super::loop_plan::FRAMES;
use super::loop_world::{Policy, WEEK, run};
use crate::sched::drive::frames::{Driven, every, first_said_difference, sparse, watch_differs};

/// The shell's scan interval, seconds.
const TICK_S: i64 = 2;
/// The day driven both ways, from the start of the week the loop counts.
const SPAN_S: i64 = 24 * 3600;

#[test]
fn sched_level2_closed_loop_day_passed_at_events_and_due_searches_and_logs_as_every_two_seconds() {
    FRAMES.with(|f| *f.borrow_mut() = Some(Vec::new()));
    run(1000, Policy::Planner { bias: 1.0 / 3.0, short: 1.0 / 3.0, shell: true });
    let all = FRAMES.with(|f| f.borrow_mut().take()).expect("the readings");
    let frames: Vec<_> = all.into_iter().filter(|f| (WEEK..=WEEK + SPAN_S).contains(&f.at)).collect();
    assert!(frames.iter().all(|f| (f.at - WEEK) % TICK_S == 0), "the readings are on the tick");
    let every = every(&frames, TICK_S);
    let sparse = sparse(&frames, TICK_S);
    let searched = |d: &Driven| d.said.iter().filter(|s| s.1).count();
    let differs = watch_differs(&every, &sparse);
    println!("closed-loop day, {} readings: every {TICK_S} s {} passes, {} searches, {} unheld; at events and due {} passes, {} searches, {} unheld; watch lists differ {differs:?}; on clock-only re-times every {TICK_S} s: {} gain-gone cancels, {} deadlines entering the horizon", frames.len(), every.watched.len(), searched(&every), every.unheld.len(), sparse.watched.len(), searched(&sparse), sparse.unheld.len(), every.gain_gone, every.entered);
    let first = first_said_difference(&every, &sparse);
    assert!(first.is_none(), "first difference at {first:?}: every {:?} / sparse {:?}", first.and_then(|k| every.said.get(k)), first.and_then(|k| sparse.said.get(k)));
    assert_eq!(sparse.unheld, every.unheld);
    assert_eq!(differs, [0, 0, 0, 0]);
}
