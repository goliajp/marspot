//! A pane refused by an account shut for days goes where it lasts
//! longest; one refused by an account that takes it again within
//! `MUST_LAST_H` waits for it as before.

use marspot::cc_usage::{CcAccount, CcModelLimit, CcUsage};

use super::super::*;
use crate::plugins::allocation::FiveHour;
use crate::plugins::claudecode::rooms::rooms_for;

/// 2026-12-12 11:25:11Z, unix seconds.
const NOW: i64 = 1_797_074_711;

/// Every account's feed row as the main thread judges it: P4, P11 and
/// P12 allowed, the rest refusing.
fn rooms() -> Vec<(u8, Room)> {
    let row = |n: u8| CcAccount {
        name: format!("Claude {n}"),
        email: format!("p{n}"),
        status: if matches!(n, 4 | 11 | 12) { "allowed" } else { "rejected" }.into(),
        util_5h: None,
        util_7d: Some(0.5),
        reset_5h: None,
        reset_7d: Some(NOW + 100 * 3600),
        model_limits: vec![CcModelLimit { label: "Fable".into(), util: Some(0.5), reset: Some(NOW + 100 * 3600), span_secs: Some(604_800) }],
        collected_at: NOW - 5,
        limits_as_of: None,
        as_of_5h: None,
        as_of_7d: None,
        tier: "default_claude_max_20x".into(),
        login: Default::default(),
        read_at_profile: None,
        account_id: None,
    };
    let ids: Vec<u8> = (1..=12).collect();
    let usage = CcUsage { generated_at: NOW, accounts: ids.iter().map(|n| row(*n)).collect() };
    rooms_for(&ids, &usage.accounts, |p| Some(format!("p{p}")), NOW)
}

fn q(id: u8, r: f64, fable_used: f64, t: f64, open: bool, five: Option<FiveHour>) -> Quant {
    Quant { id, r, f: KAPPA_FABLE * (1.0 - fable_used), t, tf: t, open, stale: false, five }
}

/// The accounts as the view read them at 11:25:09 (`alloc.plan`, the
/// feed): P4 7d 84% Fable 65% renewing in 148 h, P6 at 99% of its week
/// renewing in 138 h (12-18) and Fable 80%, P11 7d 93% Fable 55% in
/// 121 h, P12 7d 78% Fable 50% in 111 h with its five-hour window at
/// 6% renewing in 4.25 h; every other account refusing, renewing 18 to
/// 136 hours on.
fn accounts(p6: Quant) -> Vec<Quant> {
    let out = |id: u8, t: f64| q(id, 0.0, 1.0, t, false, None);
    let five12 = Some(FiveHour { left: 0.94 * 0.29, renews_h: 4.25, full: 0.29 });
    vec![
        out(1, 136.0),
        out(2, 34.0),
        out(3, 18.0),
        q(4, 0.16, 0.65, 148.0, true, None),
        out(5, 111.0),
        p6,
        out(7, 65.0),
        out(8, 90.0),
        out(9, 39.0),
        out(10, 72.0),
        q(11, 0.07, 0.55, 121.0, true, None),
        q(12, 0.22, 0.50, 111.0, true, five12),
    ]
}

/// The panes bound at 10:51 (`session.bound`), with the speeds the scan
/// measured on 12-10 (weeks an hour, Fable part) where it had them and
/// the default otherwise: on P6 the six it refused, 479 on Fable; on P4
/// 611 on Fable and 437, 482; on P11 488; on P12 441 on Fable and 432,
/// 487, 614, 1298.
const PANES: [(u64, u8, bool, f64, f64); 15] = [
    (428, 6, false, 0.015_402, 0.011_276),
    (429, 6, false, 0.0067, 0.0),
    (430, 6, false, 0.0067, 0.0),
    (479, 6, true, 0.027_290, 0.021_559),
    (481, 6, false, 0.002_152, 0.000_465),
    (483, 6, false, 0.002_635, 0.000_442),
    (437, 4, false, 0.006_532, 0.000_018),
    (482, 4, false, 0.002_880, 0.0),
    (611, 4, true, 0.008_822, 0.004_451),
    (488, 11, false, 0.011_526, 0.001_764),
    (432, 12, false, 0.000_817, 0.0),
    (441, 12, true, 0.0067, 0.0067),
    (487, 12, false, 0.0067, 0.0),
    (614, 12, false, 0.009_760, 0.001_221),
    (1298, 12, false, 0.006_922, 0.000_342),
];

fn class(fable: bool) -> Class {
    if fable { Class::Restricted } else { Class::Plain }
}

fn view(p6: Quant) -> View {
    let panes: Vec<PaneRow> = PANES.iter().map(|(sid, on, fable, rate, _)| (*sid, *on, class(*fable), *rate, false)).collect();
    let fable = PANES.iter().map(|(sid, _, _, _, a)| (*sid, *a)).collect();
    let b_f = PANES.iter().map(|p| p.4).sum();
    let b_n = PANES.iter().map(|p| p.3 - p.4).sum();
    View { accounts: accounts(p6), b_f, b_n, panes, rest: IdMap::default(), rule: crate::plugins::allocation::replay::Rule::waste(0), tokens: IdMap::default(), fable, fixed: Vec::new(), left: IdMap::default(), spread: Vec::new() }
}

/// The pass over P6's refused panes in the sweep's order, each move
/// counted where it went before the next choice.
fn pass(view: &mut View, rooms: &[(u8, Room)]) -> Vec<(u64, Move)> {
    let mut out = Vec::new();
    for (sid, on, fable, _, _) in PANES.iter().filter(|p| p.1 == 6) {
        let (m, _) = view.must_move(rooms, *sid, *on, class(*fable));
        if let Move::To(to) = m {
            view.placed(*sid, to);
        }
        out.push((*sid, m));
    }
    out
}

/// 11:25:11Z: P6 refused every model, its week back on 12-18.  The five
/// plain panes went to P12 and P11, and Fable pane 479 was held: no
/// account carried it for `MUST_LAST_H` with the panes sent before it.
/// Staying gave it nothing for six days; it now goes where it lasts
/// longest of the accounts with Fable left, the panes sent this pass
/// counted there: P12.
#[test]
fn allocation_view_a_fable_pane_on_an_account_shut_for_days_is_moved_not_held() {
    let rooms = rooms();
    let mut v = view(q(6, 0.01, 0.80, 138.0, true, None));
    let moves = pass(&mut v, &rooms);
    let to479 = moves.iter().find(|m| m.0 == 479).map(|m| m.1.clone());
    // P12 holds the most Fable and its five-hour window renews within the run
    assert_eq!(to479, Some(Move::To(12)), "{moves:?}");
    assert!(moves.iter().all(|m| matches!(m.1, Move::To(4 | 11 | 12))), "every pane leaves P6: {moves:?}");
    // of the accounts with Fable left it lasts longest where it went
    let Some(Move::To(to)) = to479 else { unreachable!() };
    let inputs = v.inputs(&rooms, 479, 6, Class::Restricted, MUST_LAST_H);
    let lasts = |id: u8| {
        let k = inputs.accounts.iter().position(|q| q.id == id).unwrap();
        let shut = v.accounts.iter().find(|q| q.id == 6).unwrap().back_in_h(Class::Restricted);
        waste::forecast(&inputs.accounts[k], &inputs.loads[k], Some((inputs.mover, shut)), inputs.kappa, shut).out(Class::Restricted).unwrap_or(shut)
    };
    for other in [4u8, 11, 12] {
        assert!(lasts(to) >= lasts(other), "P{to} {} h, P{other} {} h", lasts(to), lasts(other));
    }
}

/// The same pass with P6 shut only by its five-hour window, renewing in
/// two hours: the fallback for an account shut for days names nothing,
/// so the pass is the one before it, and the panes no account carries
/// for `MUST_LAST_H` wait for the window.
#[test]
fn allocation_view_a_pane_whose_account_renews_within_the_horizon_still_waits() {
    let rooms = rooms();
    let five = Some(FiveHour { left: 0.0, renews_h: 2.0, full: 0.29 });
    let p6 = q(6, 0.5, 0.2, 138.0, true, five);
    let v = view(p6.clone());
    for (sid, _, fable, _, _) in PANES.iter().filter(|p| p.1 == 6) {
        let inputs = v.inputs(&rooms, *sid, 6, class(*fable), MUST_LAST_H);
        assert_eq!(v.outlasting(&inputs, 6), None, "sid={sid}: P6 is back within the horizon");
    }
    let mut v = view(p6);
    let moves = pass(&mut v, &rooms);
    assert_eq!(moves.iter().find(|m| m.0 == 479).map(|m| m.1.clone()), Some(Move::Hold(NOWHERE)), "{moves:?}");
}

/// A target at its last feed percent reads spent, and the account would
/// turn the pane away again within minutes: with P4 at 1% of its week
/// (or a Fable pane's window at its last percent) the only account that
/// takes the pane, the pane off P6 is held, not sent there.
#[test]
fn allocation_view_a_pane_shut_for_days_is_not_sent_to_an_account_at_its_last_percent() {
    let rooms = rooms();
    for (sid, fable, p4) in [(429u64, false, q(4, 0.01, 0.2, 148.0, true, None)), (479, true, q(4, 0.5, 0.99, 148.0, true, None))] {
        let mut v = view(q(6, 0.01, 0.80, 138.0, true, None));
        for a in v.accounts.iter_mut().filter(|a| matches!(a.id, 11 | 12)) {
            *a = q(a.id, 0.0, 1.0, a.t, false, None);
        }
        let k = v.accounts.iter().position(|a| a.id == 4).unwrap();
        v.accounts[k] = p4;
        let inputs = v.inputs(&rooms, sid, 6, class(fable), MUST_LAST_H);
        assert_eq!(v.outlasting(&inputs, 6), None, "sid={sid}: P4 reads spent for it");
        assert!(matches!(v.must_move(&rooms, sid, 6, class(fable)).0, Move::Hold(_)), "sid={sid}");
    }
}

/// The accounts the spread values and the pane plan read come from the
/// feed rows through the account model: P6's row at 11:25 (`rejected`,
/// its week at 99%, Fable at 80%) reads closed, and shut past
/// `MUST_LAST_H` for both classes, so leaving it is valued as leaving an
/// account shut for days.
#[test]
fn allocation_view_a_refusing_feed_row_reads_closed_and_shut_for_days() {
    let row = CcAccount {
        name: "Claude 6".into(),
        email: "p6".into(),
        status: "rejected".into(),
        util_5h: None,
        util_7d: Some(0.99),
        reset_5h: None,
        reset_7d: Some(NOW + 138 * 3600),
        model_limits: vec![CcModelLimit { label: "Fable".into(), util: Some(0.8), reset: Some(NOW + 138 * 3600), span_secs: Some(604_800) }],
        collected_at: NOW - 5,
        limits_as_of: None,
        as_of_5h: None,
        as_of_7d: None,
        tier: "default_claude_max_20x".into(),
        login: Default::default(),
        read_at_profile: None,
        account_id: None,
    };
    let a = crate::plugins::claudecode::account::account(6, &row, None, None, KAPPA_FABLE, NOW);
    let q6 = crate::plugins::claudecode::allocation_inputs::account_in(&a, NOW).unwrap().quant(NOW, 0.0);
    assert!(!q6.open, "{q6:?}");
    for c in [Class::Plain, Class::Restricted] {
        assert!(!q6.accepts(c) && q6.back_in_h(c) > MUST_LAST_H, "{c:?}: {q6:?}");
    }
}
