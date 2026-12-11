//! Which moves count against the limits, in a dry run and live, and
//! across a change of mode and a restart.

use std::fs;

use super::super::super::allocation_events::{Event, EventLog};
use super::*;

const NOW: i64 = 1_795_530_644;

fn ev(at: i64, kind: &str, detail: &str) -> Event {
    Event { at, sid: 1, kind: kind.into(), profile: Some(2), class: "plain".into(), detail: detail.into() }
}

/// (hourly band, the pane's week)
fn counts(a: &Allocation) -> (usize, usize) {
    (a.band_moves.len(), a.last.get(&1).map_or(0, |l| l.rest_moves.len()))
}

/// Live, every switch the scheduler chooses counts against the fleet's
/// day; a move off an out account, a refused helper's, one off an account
/// that will not last two hours, a person's own by the badge and the
/// correction of a failed switch put back do not.
#[test]
fn allocation_caps_every_switch_made_counts_against_the_day() {
    let dir = std::env::temp_dir().join(format!("marspot-alloc-caps-day-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut main = EventLog::new(dir.clone());
    for (k, why) in ["waste", "lapse", "leave_early among=P1", "out", "helper", "plan", "u_out", "badge", "relaunch"].iter().enumerate() {
        main.append(&ev(NOW - 900 + k as i64, "moved", &format!("from=P2 why={why}"))).unwrap();
    }
    let mut a = Allocation::new(dir.clone());
    a.set_live(true, NOW);
    a.rebuild(NOW);
    assert_eq!(a.day_moves.len(), 4);
    fs::remove_dir_all(&dir).unwrap();
}

/// The planner's order that averts a refusal (`plan_exempt`) is left out
/// of the fleet's day only: the hourly band and the pane's week count it
/// as any planned move, live as the line comes and read back after a
/// restart.
#[test]
fn allocation_caps_an_exempt_planned_move_counts_in_the_hour_and_the_pane_s_week() {
    let dir = std::env::temp_dir().join(format!("marspot-alloc-caps-exempt-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut main = EventLog::new(dir.clone());
    main.append(&ev(NOW - 3000, "bound", "")).unwrap();
    let mut a = Allocation::new(dir.clone());
    a.rebuild(NOW - 900);
    a.set_live(true, NOW - 900);
    main.append(&ev(NOW - 800, "moved", &format!("from=P2 why={}", clock::EXEMPT_ORDER))).unwrap();
    a.count_made(NOW - 800);
    assert_eq!((counts(&a), a.day_moves.len()), ((1, 1), 0), "live");
    main.append(&ev(NOW - 700, "moved", "from=P2 why=plan")).unwrap();
    a.count_made(NOW - 700);
    assert_eq!((counts(&a), a.day_moves.len()), ((2, 2), 1), "a planned move counts in all three");
    let mut again = Allocation::new(dir.clone());
    again.set_live(true, NOW);
    again.rebuild(NOW);
    assert_eq!((counts(&again), again.day_moves.len()), ((2, 2), 1), "read back after a restart");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn allocation_caps_count_would_moves_in_a_dry_run_and_moves_made_live() {
    let dir = std::env::temp_dir().join(format!("marspot-alloc-caps-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut main = EventLog::new(dir.clone());
    main.append(&ev(NOW - 3000, "bound", "")).unwrap();
    // three would-moves in the dry run, and one move of the pane's made
    main.append(&ev(NOW - 2000, "would_move", "to=P1 why=plan acc=")).unwrap();
    main.append(&ev(NOW - 1000, "would_move", "to=P3 why=rescue acc=")).unwrap();
    main.append(&ev(NOW - 900, "would_move", "to=P3 why=lapse here=2")).unwrap();
    main.append(&ev(NOW - 500, "moved", "from=P2 why=leave_early among=P1")).unwrap();
    // a move nothing chose by plan counts against neither
    main.append(&ev(NOW - 400, "moved", "from=P2 why=out")).unwrap();

    let mut a = Allocation::new(dir.clone());
    a.rebuild(NOW);
    assert_eq!(counts(&a), (3, 3), "dry run: what live would have done, a lapse move in the band");

    a.set_live(true, NOW);
    assert_eq!(counts(&a), (0, 1), "live: only the move made; leaving early is no band move");
    main.append(&ev(NOW + 5, "moved", "from=P1 why=plan acc=")).unwrap();
    main.append(&ev(NOW + 6, "would_move", "to=P3 why=plan acc=")).unwrap();
    a.count_made(NOW + 10);
    assert_eq!(counts(&a), (1, 2), "a move the main thread made since; a would-move is not one");
    a.count_made(NOW + 12);
    assert_eq!(counts(&a), (1, 2), "each counted once");
    let day = a.day_moves.len();
    main.append(&ev(NOW + 13, "moved", "from=P1 why=relaunch")).unwrap();
    a.count_made(NOW + 14);
    assert_eq!(a.day_moves.len(), day, "a failed switch's pane put back is no move made");

    a.set_live(false, NOW + 20);
    assert_eq!(counts(&a), (4, 4), "back to the dry run: every would-move of the last hour and week");

    // a restart while live counts the moves made, not the would-moves
    let mut again = Allocation::new(dir.clone());
    again.set_live(true, NOW + 30);
    again.rebuild(NOW + 30);
    assert_eq!(counts(&again), (1, 2));
    fs::remove_dir_all(&dir).unwrap();
}

/// A day of moves off accounts running short and of refused helpers
/// leaves the whole allowance to the chosen moves, and the chosen moves
/// are still capped by it.
#[test]
fn allocation_caps_moves_off_short_accounts_and_refused_helpers_leave_the_day_to_chosen_moves() {
    let dir = std::env::temp_dir().join(format!("marspot-alloc-caps-short-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut main = EventLog::new(dir.clone());
    for k in 0..12 {
        let why = if k % 2 == 0 { "leave_early among=P3" } else { "helper" };
        main.append(&ev(NOW - 30_000 + k, "moved", &format!("from=P1 why={why}"))).unwrap();
    }
    let per_day = crate::plugins::allocation::waste::PARAMS.per_day;
    for k in 0..per_day as i64 - 1 {
        main.append(&ev(NOW - 20_000 + k, "moved", "from=P3 why=waste here=3")).unwrap();
    }
    let mut a = Allocation::new(dir.clone());
    a.rebuild(NOW);
    a.set_live(true, NOW);
    assert_eq!(a.day_moves.len(), per_day - 1, "only the chosen moves count");
    let (_, left) = a.hand_over(None, &[], 16);
    assert!(left.rest_ok(), "one more chosen move fits the day: {left:?}");
    main.append(&ev(NOW + 5, "moved", "from=P3 why=waste here=3")).unwrap();
    main.append(&ev(NOW + 6, "moved", "from=P1 why=leave_early among=P3")).unwrap();
    a.count_made(NOW + 10);
    let (_, left) = a.hand_over(None, &[], 16);
    assert!(!left.rest_ok(), "the chosen moves fill the day: {left:?}");
    fs::remove_dir_all(&dir).unwrap();
}

/// Eight forced moves off accounts that ran out earlier in the day leave
/// the day's allowance for a move that saves lapsing quota untouched.
#[test]
fn allocation_caps_a_morning_of_out_moves_leaves_room_for_a_waste_move() {
    let dir = std::env::temp_dir().join(format!("marspot-alloc-caps-out-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut main = EventLog::new(dir.clone());
    for k in 0..8 {
        main.append(&ev(NOW - 30_000 + k, "moved", "from=P1 why=out")).unwrap();
    }
    for k in 0..4 {
        main.append(&ev(NOW - 20_000 + k, "moved", "from=P3 why=waste here=3")).unwrap();
    }
    let mut a = Allocation::new(dir.clone());
    a.set_live(true, NOW);
    a.rebuild(NOW);
    assert_eq!(a.day_moves.len(), 4, "only the chosen moves count");
    let (_, left) = a.hand_over(None, &[], 16);
    assert!(left.rest_ok(), "a waste move still fits the day: {left:?}");
    fs::remove_dir_all(&dir).unwrap();
}

/// A move onto lapsing week is remembered until the account it went to
/// renews, read from the inputs its line carries, and read back after a
/// restart; a would-move in a dry run likewise.  A turn's start is read
/// back from the busy and rest lines.
#[test]
fn allocation_caps_a_lapse_move_is_remembered_until_its_target_renews() {
    let dir = std::env::temp_dir().join(format!("marspot-alloc-caps-lapse-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut main = EventLog::new(dir.clone());
    let inputs = "here=5 class=plain rate=0.02 kappa=- bf=0 bn=0.02 acc=5:0.5:0.5:100:100:1:0;11:0.3:0.3:5:5:1:0 loads=0:0.02;0:0 kind=busy turn_h=2 since=- left= band=0 stale_feed=0 keeps=0 week=0";
    main.append(&ev(NOW - 9000, "busy", "")).unwrap();
    main.append(&ev(NOW - 8000, "rest", "")).unwrap();
    main.append(&ev(NOW - 7000, "busy", "")).unwrap();
    main.append(&Event { profile: Some(11), ..ev(NOW - 600, "moved", &format!("from=P5 why=lapse-working {inputs}")) }).unwrap();
    main.append(&ev(NOW - 500, "would_move", &format!("to=P11 why=lapse-inflight {inputs}"))).unwrap();
    let mut live = Allocation::new(dir.clone());
    live.set_live(true, NOW);
    live.rebuild(NOW);
    let l = live.last.get(&1).unwrap();
    assert_eq!((l.lapse_until, l.busy_since), (Some(NOW - 600 + 5 * 3600), Some(NOW - 7000)));
    let mut dry = Allocation::new(dir.clone());
    dry.rebuild(NOW);
    assert_eq!(dry.last.get(&1).unwrap().lapse_until, Some(NOW - 500 + 5 * 3600));
    // a move for another reason leaves no such memory
    main.append(&Event { sid: 2, profile: Some(11), ..ev(NOW - 400, "moved", &format!("from=P5 why=waste {inputs}")) }).unwrap();
    let mut other = Allocation::new(dir.clone());
    other.set_live(true, NOW);
    other.rebuild(NOW);
    assert_eq!(other.last.get(&2).and_then(|l| l.lapse_until), None);
    fs::remove_dir_all(&dir).unwrap();
}

/// A lapse move whose switch failed and put the pane back is no move
/// made: the pane keeps its move onto lapsing week, live as the lines
/// come and when they are read back after a restart.  The correction of
/// a later move elsewhere leaves a move that landed remembered.
#[test]
fn allocation_caps_a_lapse_move_put_back_does_not_spend_the_pane_s_lapse_move() {
    let dir = std::env::temp_dir().join(format!("marspot-alloc-caps-lapse-back-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let mut main = EventLog::new(dir.clone());
    let inputs = "here=5 class=plain rate=0.02 kappa=- bf=0 bn=0.02 acc=5:0.5:0.5:100:100:1:0;11:0.3:0.3:5:5:1:0 loads=0:0.02;0:0 kind=busy turn_h=2 since=- left= band=0 stale_feed=0 keeps=0 week=0";
    let lapse = |at: i64| Event { profile: Some(11), ..ev(at, "moved", &format!("from=P5 why=lapse-working {inputs}")) };
    let back = |at: i64, to: u8, from: u8| Event { profile: Some(from), ..ev(at, "moved", &format!("from=P{to} why=relaunch")) };
    main.append(&ev(NOW - 7000, "busy", "")).unwrap();
    let mut live = Allocation::new(dir.clone());
    // going live after the rebuild starts reading new lines from here
    live.rebuild(NOW - 900);
    live.set_live(true, NOW - 900);
    main.append(&lapse(NOW - 800)).unwrap();
    live.count_made(NOW - 800);
    assert_eq!(live.last.get(&1).unwrap().lapse_until, Some(NOW - 800 + 5 * 3600));
    main.append(&back(NOW - 790, 11, 5)).unwrap();
    live.count_made(NOW - 790);
    assert_eq!(live.last.get(&1).unwrap().lapse_until, None, "put back: not spent");
    let mut again = Allocation::new(dir.clone());
    again.set_live(true, NOW);
    again.rebuild(NOW);
    assert_eq!(again.last.get(&1).unwrap().lapse_until, None, "read back after a restart");
    // a lapse move that landed, then a failed move from P11 to P7
    main.append(&lapse(NOW - 600)).unwrap();
    main.append(&Event { profile: Some(7), ..ev(NOW - 500, "moved", "from=P11 why=waste") }).unwrap();
    main.append(&back(NOW - 490, 7, 11)).unwrap();
    let mut landed = Allocation::new(dir.clone());
    landed.set_live(true, NOW);
    landed.rebuild(NOW);
    assert_eq!(landed.last.get(&1).unwrap().lapse_until, Some(NOW - 600 + 5 * 3600));
    fs::remove_dir_all(&dir).unwrap();
}
