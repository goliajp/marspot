//! The planner as the made-up day drives it, passed every two seconds
//! as the shell's scan does and passed only at the day's scans and at
//! the moments `due` names: both search at the same moments, log the
//! same lines and watch the same switches.
//!
//! The day's scans (a minute apart) are the events.  Between two of
//! them the planner's input moves only with the clock: hours to a
//! renewal, to a pane's earliest switch, to its going back.  A re-time
//! on such inputs keeps the standing windows where the last scan put
//! them, and the standing structure stops holding (a keeper's latest
//! moment leaving the horizon, a switch no longer in time) only where
//! two of the grid's quantities meet, a moment `due` names; the pass
//! that finds it searches at once.

pub(super) use marspot_agent::sched::drive::frames::Frame;
use marspot_agent::sched::drive::frames::{every, first_said_difference, sparse, watch_differs};

/// The shell's scan interval, seconds.
const TICK_S: i64 = 2;
/// The watch lists' differences at the sparse driver's passes:
/// switches, exemption, a moment, a gain.
const WATCH_DIFFERS: [usize; 4] = [0, 0, 0, 0];

#[test]
fn allocation_fixture_day_passed_at_events_and_due_searches_and_logs_as_every_two_seconds() {
    let (_, frames) = super::fixture_tests::run_framed();
    let start = frames[0].at;
    assert!(frames.iter().all(|f| (f.at - start) % TICK_S == 0), "the scans are on the tick");
    let every = every(&frames, TICK_S);
    let sparse = sparse(&frames, TICK_S);
    let searched = |d: &marspot_agent::sched::drive::frames::Driven| d.said.iter().filter(|s| s.1).count();
    let differs = watch_differs(&every, &sparse);
    println!("every {TICK_S} s: {} passes, {} searches; at events and due: {} passes, {} searches; {} passes searched or logged, {} because the structure stopped holding ({} sparse); watch lists differ {differs:?}; on clock-only re-times every {TICK_S} s: {} gain-gone cancels, {} deadlines entering the horizon", every.watched.len(), searched(&every), sparse.watched.len(), searched(&sparse), sparse.said.len(), every.unheld.len(), sparse.unheld.len(), every.gain_gone, every.entered);
    let first = first_said_difference(&every, &sparse);
    assert!(first.is_none(), "first difference at {first:?}: every {:?} / sparse {:?}", first.and_then(|k| every.said.get(k)), first.and_then(|k| sparse.said.get(k)));
    assert!(sparse.watched.len() * 4 < every.watched.len(), "due skips most ticks");
    assert_eq!(sparse.unheld, every.unheld);
    assert_eq!(differs, WATCH_DIFFERS);
}
