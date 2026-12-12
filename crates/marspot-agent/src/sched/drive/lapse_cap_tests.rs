//! Today's rule on the fleet of 2026-12-10 07:01Z: P11 renews in five
//! hours with 70% of its week unused, and its five-hour windows until
//! then carry about 50 points.  The moves onto it stop where those
//! windows stop carrying the panes there, every pane idle or, through
//! the main thread's gate, most of them with background work running.

use std::time::Duration;

use super::day::DayLeft;
use super::gate::Pane as Facts;
use super::sweep::{Desk, DeskPane, carry_out};
use super::today::{Pane, Scene, class_of, demand};
use crate::quota::replay::Why;
use crate::quota::room::{FIVE_HOUR_SPENT, Room};
use crate::quota::{Class, FIVE_FULL, FIVE_H, FiveHour, KAPPA_FABLE, Quant};

const FLEET: &str = include_str!("../../../tests/fixtures/sched_lapse_20261210_07z.tsv");

const NOW: i64 = 1_796_886_102;

fn fleet() -> (Vec<Quant>, Vec<Pane>) {
    let (mut accounts, mut panes) = (Vec::new(), Vec::new());
    for line in FLEET.lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = line.split('\t').collect();
        let n = |k: usize| f[k].parse::<f64>().expect("a number");
        match f[0] {
            "account" => {
                let (used, t) = (n(2), n(4));
                let five = (f[6] != "-").then(|| FiveHour { left: (1.0 - n(6)) * FIVE_FULL, renews_h: n(7), full: FIVE_FULL });
                accounts.push(Quant { id: f[1].parse().expect("an id"), r: 1.0 - used, f: KAPPA_FABLE * (1.0 - n(3)), t, tf: t, open: used < 1.0, stale: false, window_unread: false, five });
            }
            "pane" => {
                let (a, b) = (n(3) / 100.0, n(4) / 100.0);
                let class = class_of(if a > 0.0 { Class::Restricted } else { Class::Plain }, a);
                let profile = f[2].parse().expect("an id");
                panes.push(Pane { sid: f[1].parse().expect("a sid"), profile, class, f: a, n: b, known: true, tokens: None, out: false, helper: false, resting: true, marked: false, bound_at: None, left: None, rest_moves: Vec::new(), busy_since: None, lapse_until: None });
            }
            _ => panic!("{line}"),
        }
    }
    (accounts, panes)
}

/// One scan of today's rule over the fleet: each pane's decision, the
/// moves decided earlier in the scan loading the accounts the later
/// ones read.
fn scan(accounts: Vec<Quant>, panes: Vec<Pane>) -> Vec<(u64, u8, Why)> {
    let rates: Vec<(f64, f64)> = panes.iter().map(|x| (x.f, x.n)).collect();
    let mut s = Scene::new(NOW, accounts, demand(&rates, 0.0), panes, false, 0);
    (0..s.panes.len()).filter_map(|i| s.decide(i, 0).to.map(|(to, why)| (s.panes[i].sid, to, why))).collect()
}

/// The most an hour `w`'s windows let an account renewing in `t` hours
/// be used at one steady speed: the running window over what is left of
/// it, then a full one over each five hours until the renewal, each
/// only until it reads spent.
fn steady_most(w: FiveHour, t: f64) -> f64 {
    let unserved = (1.0 - FIVE_HOUR_SPENT) * w.full;
    let first = (w.left - unserved) / w.renews_h.min(t);
    let next = if t > w.renews_h { (w.full - unserved) / FIVE_H.min(t - w.renews_h) } else { f64::INFINITY };
    first.min(next)
}

#[test]
fn sched_drive_lapse_today_moves_onto_p11_only_what_its_five_hour_windows_carry() {
    let (accounts, panes) = fleet();
    let p11 = accounts.iter().find(|q| q.id == 11).expect("P11").clone();
    let w = p11.five.expect("P11's window");
    let moves = scan(accounts.clone(), panes.clone());
    let onto: Vec<&(u64, u8, Why)> = moves.iter().filter(|m| m.1 == 11).collect();
    let rate = |sid: u64| panes.iter().find(|x| x.sid == sid).map(Pane::rate).expect("a pane");
    let there: f64 = panes.iter().filter(|x| x.profile == 11).map(Pane::rate).sum();
    let load = there + onto.iter().map(|m| rate(m.0)).sum::<f64>();
    // a pane moved there stays past the renewal, where a full window
    // reads spent at 0.98 of it and the account refuses the panes there
    let most = steady_most(w, p11.t).min(FIVE_HOUR_SPENT * w.full / FIVE_H);
    println!("moves {moves:?}; P11 {:.2} points an hour, its windows carry {:.2}", 100.0 * load, 100.0 * most);
    assert!(!onto.is_empty(), "nothing moved onto P11: {moves:?}");
    assert!(load <= most + 1e-9, "P11 loaded past its windows: {:.2} against {:.2} points an hour: {moves:?}", 100.0 * load, 100.0 * most);
    // full: a pane left on P5 that still fits under the windows stays
    // for its own reasons: with the moves made and P11 read with no
    // window, the rule moves it nowhere either
    let mut after = panes.clone();
    after.iter_mut().filter(|x| onto.iter().any(|m| m.0 == x.sid)).for_each(|x| x.profile = 11);
    let fits: Vec<usize> = (0..after.len()).filter(|&i| after[i].profile == 5 && load + after[i].rate() <= most).collect();
    let mut open = accounts.clone();
    open.iter_mut().filter(|q| q.id == 11).for_each(|q| q.five = None);
    let rates: Vec<(f64, f64)> = after.iter().map(|x| (x.f, x.n)).collect();
    let s = Scene::new(NOW, open, demand(&rates, 0.0), after.clone(), false, 0);
    let unwindowed: Vec<(u64, Option<(u8, Why)>)> = fits.iter().map(|&i| (after[i].sid, s.clone().decide(i, 0).to)).collect();
    assert!(unwindowed.iter().all(|(_, to)| to.is_none_or(|t| t.0 != 11)), "P11 at {load} of {most}, a pane that fits moves without the window: {unwindowed:?}: {moves:?}");
    // every move onto P11 uses week P11 would lapse at its renewal
    assert!(onto.iter().all(|m| m.2 == Why::LapseBoundary), "{moves:?}");
}

/// Without a five-hour window read on any account the scan moves what it
/// moved before the window was respected.
#[test]
fn sched_drive_lapse_today_without_a_five_hour_window_is_unchanged() {
    let (mut accounts, panes) = fleet();
    accounts.iter_mut().for_each(|q| q.five = None);
    let moves = scan(accounts, panes);
    let sids: Vec<u64> = moves.iter().filter(|m| m.1 == 11).map(|m| m.0).collect();
    println!("moves {moves:?}");
    assert_eq!(sids, BEFORE_NO_WINDOW);
}

/// What the scan moved onto P11 with no window read, before the window
/// was respected: every pane on P5 but 429 and 432.
const BEFORE_NO_WINDOW: [u64; 11] = [428, 430, 437, 479, 481, 483, 487, 488, 611, 614, 1298];

/// The main thread's facts of a pane resting for ten minutes, with
/// background work running when `in_flight`.
fn at_desk(in_flight: bool) -> DeskPane {
    let facts = Facts { awaiting_user: true, user_here: false, work_in_flight: in_flight, own_timer: false, idle_for: Duration::from_secs(600), since_last: None, move_in_flight: false, host_load: None, helper_bound: false };
    DeskPane { facts, resting: true, model: Some("opus".into()) }
}

/// The desk at `NOW` over `accounts`, each pane's facts by `in_flight`.
fn desk(accounts: &[Quant], panes: &[Pane], in_flight: impl Fn(u64) -> bool) -> Desk {
    let mail = |id: u8| format!("P{id}");
    let renews = |q: &Quant| NOW + (q.t * 3600.0) as i64;
    let room = |q: &Quant| Room::Known { status: "allowed".into(), util_5h: None, util_7d: Some(1.0 - q.r), reset_7d: renews(q), models: vec![("fable".into(), Some(1.0 - q.f / KAPPA_FABLE))], models_measured_at: NOW, measured_at: NOW };
    let feed = accounts.iter().map(|q| super::burn::Usage { email: mail(q.id), util_7d: Some(1.0 - q.r), reset_7d: Some(renews(q)), collected_at: NOW, ..Default::default() }).collect();
    let panes = panes.iter().map(|x| at_desk(in_flight(x.sid))).collect();
    Desk { panes, feed, rooms: accounts.iter().map(|q| (q.id, room(q))).collect(), profiles: accounts.iter().map(|q| (q.id, Some(mail(q.id)))).collect(), now: NOW, busy: f64::INFINITY, waste: true, ..Desk::default() }
}

/// The panes that had background work running that morning: every one
/// on P5 but 429 and 614.
fn in_flight(sid: u64) -> bool {
    ![429, 614, 441, 482, 485].contains(&sid)
}

/// Passes of today's rule and the main thread's gate over the fleet,
/// each pass seeing the moves before it, until one moves nothing, most
/// panes with background work running.  The panes P11's windows carry
/// go, a move that ends background work only in a pass where no pane at
/// a turn boundary moves, and none past what the windows carry until
/// they read spent: a pane whose work was ended stays past the renewal,
/// so the full window running then must carry it too.
#[test]
fn sched_drive_lapse_today_through_the_gate_moves_onto_p11_what_its_windows_carry() {
    let (accounts, mut panes) = fleet();
    let p11 = accounts.iter().find(|q| q.id == 11).expect("P11").clone();
    let w = p11.five.expect("P11's window");
    let most = steady_most(w, p11.t).min(FIVE_HOUR_SPENT * w.full / FIVE_H);
    let mut moved = Vec::new();
    for _ in 0..panes.len() {
        let rates: Vec<(f64, f64)> = panes.iter().map(|x| (x.f, x.n)).collect();
        let scene = Scene::new(NOW, accounts.clone(), demand(&rates, 0.0), panes.clone(), false, 0);
        let mut s = scene.clone();
        let mut decided = vec![None; panes.len()];
        for i in s.order() {
            decided[i] = s.decide(i, 0).to;
        }
        let pass = carry_out(&scene, &decided, &desk(&accounts, &panes, in_flight), DayLeft { fleet: 16, rest: 8 });
        if pass.is_empty() {
            break;
        }
        assert!(pass.len() == 1 || pass.iter().all(|m| m.2 == Why::LapseBoundary), "a move that ends work beside another in one pass: {pass:?}");
        for &(sid, to, why) in &pass {
            let x = panes.iter_mut().find(|x| x.sid == sid).expect("a pane");
            x.profile = to;
            x.lapse_until = Some(NOW + (p11.t * 3600.0) as i64);
            moved.push((sid, to, why));
        }
    }
    let load: f64 = panes.iter().filter(|x| x.profile == 11).map(Pane::rate).sum();
    println!("moves {moved:?}; P11 {:.2} points an hour, its windows carry {:.2}", 100.0 * load, 100.0 * most);
    let onto: Vec<&(u64, u8, Why)> = moved.iter().filter(|m| m.1 == 11).collect();
    assert!(onto.len() > 1, "only {onto:?} moved onto P11");
    assert!(onto.iter().any(|m| m.2 == Why::LapseInflight), "no move ended background work: {moved:?}");
    assert!(onto.iter().all(|m| m.2.lapse()), "{moved:?}");
    assert!(load <= most + 1e-9, "P11 loaded past its windows: {:.2} against {:.2} points an hour: {moved:?}", 100.0 * load, 100.0 * most);
}
