use std::time::Duration;

use super::*;
use crate::quota::{Class, Quant};
use crate::sched::drive::today;

const NOW: i64 = 1_795_530_644;

fn quant(id: u8, r: f64) -> Quant {
    Quant { id, r, f: 0.5 * r, t: 100.0, tf: 100.0, open: true, stale: false }
}

fn room(r: f64) -> Room {
    Room::Known { status: "allowed".into(), util_5h: None, util_7d: Some(1.0 - r), reset_7d: NOW + 360_000, models: vec![("fable".into(), Some(1.0 - r))], models_measured_at: NOW, measured_at: NOW }
}

fn usage(mail: &str, r: f64) -> Usage {
    Usage { email: mail.into(), util_7d: Some(1.0 - r), reset_7d: Some(NOW + 360_000), collected_at: NOW, ..Usage::default() }
}

fn pane(sid: u64) -> today::Pane {
    today::Pane { sid, profile: 1, class: Class::Plain, f: 0.0, n: 0.001, known: true, tokens: Some(1000), out: false, helper: false, resting: true, marked: false, bound_at: None, left: None, rest_moves: Vec::new() }
}

fn facts(idle_s: u64) -> DeskPane {
    let facts = Facts { awaiting_user: true, user_here: false, work_in_flight: false, own_timer: false, idle_for: Duration::from_secs(idle_s), since_last: None, move_in_flight: false, host_load: None, helper_bound: false };
    DeskPane { facts, resting: true, model: Some("opus".into()) }
}

/// Three resting panes today's rule sends elsewhere: one still settling
/// waits, the next goes, the last waits for the pass after.
#[test]
fn sched_drive_sweep_carries_out_one_resting_move_a_pass_past_the_pane_s_own_vetoes() {
    let accounts = vec![quant(1, 0.5), quant(2, 0.9)];
    let scene = today::Scene::new(NOW, accounts, (0.0, 0.003), vec![pane(1), pane(2), pane(3)], false, 0);
    let desk = Desk { panes: vec![facts(10), facts(600), facts(600)], feed: vec![usage("a", 0.5), usage("b", 0.9)], rooms: vec![(1, room(0.5)), (2, room(0.9))], profiles: vec![(1, Some("a".into())), (2, Some("b".into()))], now: NOW, busy: 20.0, waste: true, ..Desk::default() };
    let decided = vec![Some((2, Why::Waste)); 3];
    assert_eq!(carry_out(&scene, &decided, &desk), vec![(2, 2, Why::Waste)]);
    assert!(carry_out(&scene, &decided, &Desk { dry: true, ..desk.clone() }).is_empty(), "a dry run moves nothing");
    assert!(carry_out(&scene, &decided, &Desk { waste: false, ..desk.clone() }).is_empty(), "the executor saves lapsing quota once it acts");
    let refused = Desk { rooms: vec![(1, room(0.5)), (2, room(0.0))], ..desk };
    assert!(carry_out(&scene, &decided, &refused).is_empty(), "a target that refuses the pane is none");
}
