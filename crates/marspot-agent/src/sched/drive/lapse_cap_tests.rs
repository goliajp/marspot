//! Today's rule on the fleet of 2026-12-10 07:01Z, every pane idle: P11
//! renews in five hours with 70% of its week unused, and its five-hour
//! windows until then carry about 50 points.  The waste moves onto it
//! stop where those windows stop carrying the panes there.

use super::today::{Pane, Scene, class_of, demand};
use crate::quota::replay::Why;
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
                accounts.push(Quant { id: f[1].parse().expect("an id"), r: 1.0 - used, f: KAPPA_FABLE * (1.0 - n(3)), t, tf: t, open: used < 1.0, stale: false, five });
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
/// it, then a full one over each five hours until the renewal.
fn steady_most(w: FiveHour, t: f64) -> f64 {
    let first = w.left / w.renews_h.min(t);
    let next = if t > w.renews_h { w.full / FIVE_H.min(t - w.renews_h) } else { f64::INFINITY };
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
    let most = steady_most(w, p11.t);
    println!("moves {moves:?}; P11 {:.2} points an hour, its windows carry {:.2}", 100.0 * load, 100.0 * most);
    assert!(!onto.is_empty(), "nothing moved onto P11: {moves:?}");
    assert!(load <= most + 1e-9, "P11 loaded past its windows: {:.2} against {:.2} points an hour: {moves:?}", 100.0 * load, 100.0 * most);
    // full: no pane left on P5 would still fit
    let left: Vec<f64> = panes.iter().filter(|x| x.profile == 5 && !onto.iter().any(|m| m.0 == x.sid)).map(Pane::rate).collect();
    assert!(left.iter().all(|r| load + r > most), "P11 at {load} of {most}, left on P5 {left:?}: {moves:?}");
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
