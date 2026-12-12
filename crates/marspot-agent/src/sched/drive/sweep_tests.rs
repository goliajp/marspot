use std::time::Duration;

use super::*;
use crate::quota::{Class, Quant};
use crate::sched::drive::today;

const NOW: i64 = 1_795_530_644;

const OPEN: DayLeft = DayLeft { fleet: 16, rest: 8 };

fn quant(id: u8, r: f64) -> Quant {
    Quant { id, r, f: 0.5 * r, t: 100.0, tf: 100.0, open: true, stale: false, window_unread: false, five: None }
}

fn room(r: f64) -> Room {
    Room::Known { status: "allowed".into(), util_5h: None, util_7d: Some(1.0 - r), reset_7d: NOW + 360_000, models: vec![("fable".into(), Some(1.0 - r))], models_measured_at: NOW, measured_at: NOW }
}

fn usage(mail: &str, r: f64) -> Usage {
    Usage { email: mail.into(), util_7d: Some(1.0 - r), reset_7d: Some(NOW + 360_000), collected_at: NOW, ..Usage::default() }
}

fn pane(sid: u64) -> today::Pane {
    today::Pane { sid, profile: 1, class: Class::Plain, f: 0.0, n: 0.001, known: true, tokens: Some(1000), out: false, helper: false, resting: true, marked: false, bound_at: None, left: None, rest_moves: Vec::new(), busy_since: None, lapse_until: None }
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
    assert_eq!(carry_out(&scene, &decided, &desk, OPEN), vec![(2, 2, Why::Waste)]);
    // a move onto week that lapses at its renewal is carried out alike
    let lapse = vec![Some((2, Why::LapseBoundary)); 3];
    assert_eq!(carry_out(&scene, &lapse, &desk, OPEN), vec![(2, 2, Why::LapseBoundary)]);
    assert!(carry_out(&scene, &lapse, &Desk { waste: false, ..desk.clone() }, OPEN).is_empty());
    assert!(carry_out(&scene, &decided, &Desk { dry: true, ..desk.clone() }, OPEN).is_empty(), "a dry run moves nothing");
    assert!(carry_out(&scene, &decided, &Desk { waste: false, ..desk.clone() }, OPEN).is_empty(), "the executor saves lapsing quota once it acts");
    let refused = Desk { rooms: vec![(1, room(0.5)), (2, room(0.0))], ..desk };
    assert!(carry_out(&scene, &decided, &refused, OPEN).is_empty(), "a target that refuses the pane is none");
}

/// A refused pane's move is made whatever the day leaves and takes none
/// of it: one switch left goes to a resting move, none left holds it.
#[test]
fn sched_drive_sweep_a_resting_move_waits_once_the_day_s_cap_is_used_up() {
    let accounts = vec![quant(1, 0.5), quant(2, 0.9)];
    let out = today::Pane { out: true, ..pane(1) };
    let scene = today::Scene::new(NOW, accounts, (0.0, 0.003), vec![out, pane(2), pane(3)], false, 0);
    let desk = Desk { panes: vec![facts(600); 3], feed: vec![usage("a", 0.5), usage("b", 0.9)], rooms: vec![(1, room(0.5)), (2, room(0.9))], profiles: vec![(1, Some("a".into())), (2, Some("b".into()))], now: NOW, busy: 20.0, waste: true, ..Desk::default() };
    let decided = vec![Some((2, Why::Out)), Some((2, Why::LapseBoundary)), Some((2, Why::Waste))];
    let sids = |left| carry_out(&scene, &decided, &desk, left).iter().map(|m| m.0).collect::<Vec<_>>();
    assert_eq!(sids(DayLeft { fleet: 16, rest: 2 }), vec![1, 2], "the refused pane and one resting, a lapse move like a waste one");
    assert_eq!(sids(DayLeft { fleet: 16, rest: 1 }), vec![1, 2], "the refused pane left the last slot to a resting move");
    assert_eq!(sids(DayLeft { fleet: 1, rest: 8 }), vec![1, 2], "and the fleet's last slot too");
    assert_eq!(sids(DayLeft { fleet: 0, rest: 8 }), vec![1], "the fleet's cap holds a resting move");
    assert_eq!(sids(DayLeft::NONE), vec![1], "a refused pane moves on a full day");
}

/// Two plain panes resting on an account whose week is nearly spent and
/// whose Fable only the two busy Fable panes there can use: today's
/// rule sends the plain ones to an account with week left.
fn leaving(at: i64) -> today::Scene {
    let k = crate::quota::KAPPA_FABLE;
    let accounts = vec![Quant { id: 1, r: 0.9, f: 0.0, t: 50.0, tf: 50.0, open: true, stale: false, window_unread: false, five: None }, Quant { id: 2, r: 0.2, f: k, t: 100.0, tf: 100.0, open: true, stale: false, window_unread: false, five: None }];
    let plain = |sid| today::Pane { profile: 2, ..pane(sid) };
    let fable = |sid| today::Pane { profile: 2, class: Class::Restricted, f: 0.003, n: 0.0, resting: false, ..pane(sid) };
    let panes = vec![plain(1), plain(2), fable(90), fable(91)];
    let rates: Vec<(f64, f64)> = panes.iter().map(|p| (p.f, p.n)).collect();
    today::Scene::new(at, accounts, today::demand(&rates, 0.0), panes, false, 0)
}

/// Today's rule as a policy with one move of the day left: a pass whose
/// decisions the desk holds back (every pane still settling) counts
/// nothing, so the next pass, the panes settled, still carries one out;
/// that one is counted once and the day is then full.
#[test]
fn sched_drive_today_counts_a_move_carried_out_and_never_one_held_back() {
    use crate::sched::drive::{Actions, Obs, Policy};
    let per_day = crate::quota::waste::PARAMS.per_day;
    let mut probe = leaving(NOW);
    assert!((0..2).all(|i| probe.decide(i, per_day - 1).to.is_some_and(|(_, why)| why.resting())), "both plain panes are sent away");
    let input = crate::sched::level2::Input { accounts: &[], panes: &[], young: [0.0; 2], window_full: 1.0, pi: 0.5, fleet_left: 0, notices_left: 0, stale_feed: false, limits: crate::sched::level2::Limits::STEADY };
    let mut today = today::Today::default();
    today.day = vec![NOW - 600; per_day - 1];
    let pass = |today: &mut today::Today, at: i64, idle_s: u64| {
        let mut scene = leaving(at);
        let profiles = vec![(1, Some("a".into())), (2, Some("b".into()))];
        let desk = Desk { panes: vec![facts(idle_s); 4], feed: vec![usage("a", 0.9), usage("b", 0.2)], rooms: vec![(1, room(0.9)), (2, room(0.2))], profiles, now: at, busy: 20.0, waste: true, ..Desk::default() };
        scene.desk = Some(desk);
        let obs = Obs { now: at, input: &input, refused: false, offers: 0, outside: &[], digest: None, today: Some(&scene) };
        let mut out = Actions::default();
        today.step(&obs, &mut out);
        out.moves.len()
    };
    for k in 0..3 {
        assert_eq!(pass(&mut today, NOW + 60 * k, 10), 0, "held back at the desk");
        assert_eq!(today.day.len(), per_day - 1, "a decision held back holds no slot");
    }
    assert_eq!(pass(&mut today, NOW + 300, 600), 1, "one move a pass, the last of the day");
    assert_eq!(today.day.len(), per_day, "counted once");
    assert_eq!(pass(&mut today, NOW + 360, 600), 0, "the day is full");
    assert_eq!(today.day.len(), per_day);
}

/// No switch left to the day: a resting move to a stock a five-hour
/// window rations, which lapses at its renewal and has room under the
/// window's fill, is still carried out; the same move to a stock without
/// a window waits.
#[test]
fn sched_drive_sweep_a_move_that_fills_a_rationed_stock_passes_the_day_s_cap() {
    use crate::quota::{FIVE_FULL, FiveHour};
    let five = FiveHour { left: FIVE_FULL, renews_h: 4.9, full: FIVE_FULL };
    let rationed = Quant { id: 2, r: 1.0, f: 0.5, t: 13.6, tf: 13.6, open: true, stale: false, window_unread: false, five: Some(five) };
    let desk = Desk { panes: vec![facts(600)], feed: vec![usage("a", 0.5), usage("b", 0.9)], rooms: vec![(1, room(0.5)), (2, room(0.9))], profiles: vec![(1, Some("a".into())), (2, Some("b".into()))], now: NOW, busy: 20.0, waste: true, ..Desk::default() };
    let decided = vec![Some((2, Why::Waste))];
    let scene = |to: Quant| today::Scene::new(NOW, vec![quant(1, 0.5), to], (0.0, 0.001), vec![pane(1)], false, 0);
    assert_eq!(carry_out(&scene(rationed.clone()), &decided, &desk, DayLeft::NONE), vec![(1, 2, Why::Waste)]);
    assert!(carry_out(&scene(Quant { five: None, ..rationed }), &decided, &desk, DayLeft::NONE).is_empty(), "no window: the day's cap holds it");
}
