//! Resting panes and a stock a five-hour window rations: a surplus on a
//! full one leaves for a stock that lapses, and an empty one that lapses
//! is filled past the fleet's caps on resting moves (`fill`).

use super::choose::Mover;
use super::replay::{Kind, Why};
use super::rest::BAND_PER_HOUR;
use super::waste::{PARAMS, decide};
use super::waste_five_tests::{BACKGROUND, P11_FIVE, home, p11, plain, rest_kind};
use super::{FIVE_FULL, FIVE_H, KAPPA_FABLE, Load, Quant, fill};

const FILL: f64 = FIVE_FULL / FIVE_H;

/// A resting pane's speed on this machine: about 0.011 of a week an hour.
const RESTING: f64 = 0.011;

/// P11 over-full: its panes use more than a window's fill an hour, so
/// one pane more there uses nothing it would otherwise lapse.  A surplus
/// resting pane leaves it for the stock that lapses at its renewal (P3,
/// 0.3 of a week renewing in 10 h with nothing on it) and not for the
/// stock that keeps (P4, the same 0.3 renewing in 150 h, which its own
/// panes use up before then), in either order.
#[test]
fn alloc_waste_a_surplus_on_a_full_p11_goes_to_the_stock_that_lapses() {
    let lapsing = Quant { id: 3, r: 0.3, f: KAPPA_FABLE * 0.3, t: 10.0, tf: 10.0, open: true, stale: false, five: None };
    let keeps = Quant { id: 4, t: 150.0, tf: 150.0, ..lapsing.clone() };
    let full = p11(Some(P11_FIVE));
    let m = plain(RESTING);
    // the panes on P11, `m` among them, past a window's fill
    let on_p11 = Load { restricted: 0.0, plain: FILL + 2.0 * RESTING };
    let keeps_load = Load { restricted: 0.0, plain: 0.003 };
    assert!(keeps.r < keeps_load.total() * keeps.t, "P4's panes use its stock before it renews");
    let decide_in = |accounts: Vec<Quant>, loads: Vec<Load>| decide(&accounts, &loads, m, 11, Some(KAPPA_FABLE), &rest_kind(), 0, &PARAMS);
    let all = decide_in(vec![lapsing.clone(), keeps.clone(), full.clone()], vec![Load::default(), keeps_load, on_p11]);
    assert_eq!(all, Some((3, Why::Waste)));
    let reversed = decide_in(vec![full.clone(), keeps.clone(), lapsing], vec![on_p11, keeps_load, Load::default()]);
    assert_eq!(reversed, Some((3, Why::Waste)));
    // the stock that keeps is no place for it: the surplus stays
    assert_eq!(decide_in(vec![keeps, full], vec![keeps_load, on_p11]), None);
}

/// The fleet's caps on resting moves used up: `day` moves today and the
/// hour's four already made.
fn capped(day: usize) -> (Kind, usize) {
    let Kind::Rest { keeper, since_move_h, left, demand, stale_feed, speed_known, keeps_restricted, moves_week, .. } = rest_kind() else { unreachable!() };
    (Kind::Rest { keeper, since_move_h, left, band_last_hour: BAND_PER_HOUR, demand, stale_feed, speed_known, keeps_restricted, moves_week }, day)
}

/// Eight resting panes on stale accounts (no resting move's target), the
/// first pane each pass that today's objective moves moved, its move
/// counted against the day; the passes that moved one and where to.
fn passes(target: Quant, (kind, day): (Kind, usize)) -> Vec<(usize, u8)> {
    let accounts = vec![home(1), home(2), home(3), home(4), target];
    let mut panes: Vec<(Mover, u8)> = (0..8).map(|k| (plain(RESTING), 1 + (k % 4) as u8)).collect();
    let mut moved = Vec::new();
    for pass in 0..panes.len() + 1 {
        let loads: Vec<Load> = accounts
            .iter()
            .map(|q| {
                let mut l = if q.id == 11 { Load::default() } else { BACKGROUND };
                panes.iter().filter(|(_, on)| *on == q.id).for_each(|(m, _)| l.add_mover(*m, 1.0));
                l
            })
            .collect();
        let go = panes.iter().enumerate().find_map(|(i, (m, on))| decide(&accounts, &loads, *m, *on, Some(KAPPA_FABLE), &kind, day + moved.len(), &PARAMS).map(|(to, _)| (i, to)));
        let Some((i, to)) = go else { break };
        panes[i].1 = to;
        moved.push((pass, to));
    }
    moved
}

/// P11's shape (its week lapsing in 13.6 h behind a five-hour window,
/// empty) is filled from the first pass where panes rest, the day's and
/// the hour's caps already spent: a move a pass until its panes use a
/// window's fill, and no move past that.  A stock without a window, or
/// with one and hours to spare before its renewal, stays under the caps,
/// though without them it would take a pane at once.
#[test]
fn alloc_waste_a_rationed_lapsing_stock_is_filled_past_the_caps_up_to_its_window() {
    let rationed = p11(Some(P11_FIVE));
    assert!(fill::filling(&rationed, &Load::default()));
    let need = (FILL / RESTING).ceil() as usize;
    let moved = passes(rationed, capped(PARAMS.per_day));
    assert_eq!(moved, (0..need).map(|k| (k, 11)).collect::<Vec<_>>(), "a pane a pass to P11 until it is at a window's fill");
    assert!(need as f64 * RESTING >= FILL && (need - 1) as f64 * RESTING < FILL);

    let unlimited = p11(None);
    let late = Quant { t: 150.0, tf: 150.0, ..p11(Some(P11_FIVE)) };
    assert!(late.slack_h(super::Class::Plain) > 0.0, "150 h is time enough to use the week at a window's fill");
    for q in [unlimited, late] {
        assert!(!fill::filling(&q, &Load::default()));
        assert_eq!(passes(q.clone(), capped(PARAMS.per_day)), Vec::new(), "the day's cap holds P{} {:?}", q.id, q.five);
        assert_eq!(passes(q.clone(), capped(0)), Vec::new(), "the hour's cap holds P{} {:?}", q.id, q.five);
        let free = (rest_kind(), 0);
        assert_eq!(passes(q.clone(), free).first(), Some(&(0, 11)), "uncapped, P{} {:?} takes a pane", q.id, q.five);
    }
    // the bound is the window's fill, whatever the week the stock has
    assert!(!fill::filling(&p11(Some(P11_FIVE)), &Load { restricted: 0.0, plain: FILL }));
}
