//! The five-hour window in today's objective: a cap on how fast an
//! account's week is used, so the stock it can still use before it
//! renews is bounded, and of two stocks lapsing at once the rate-limited
//! one is the more pressing.

use super::choose::{MUST_LAST_H, Mover};
use super::replay::{Inputs, Kind};
use super::waste::{PARAMS, decide, forecast, pick};
use super::{Class, EPS, FIVE_FULL, FIVE_H, FiveHour, KAPPA_FABLE, Load, Quant};

/// P11 at its first reading, 2026-12-09 22:24:25Z: nothing used, the week
/// renewing at 12:00Z (13.59 h on) and the five hours at 03:20Z (4.93 h on).
const P11_T: f64 = 13.593;
pub(super) const P11_FIVE: FiveHour = FiveHour { left: FIVE_FULL, renews_h: 4.926, full: FIVE_FULL };

pub(super) fn p11(five: Option<FiveHour>) -> Quant {
    Quant { id: 11, r: 1.0, f: KAPPA_FABLE, t: P11_T, tf: P11_T, open: true, stale: false, window_unread: false, five }
}

/// An account the panes start on: a week that lasts them, days from its
/// renewal.  Read stale, so it is no resting move's target and P11 is
/// the only place the panes may go: what is tested is how many go.
pub(super) fn home(id: u8) -> Quant {
    Quant { id, r: 1.0, f: KAPPA_FABLE, t: 150.0, tf: 150.0, open: true, stale: true, window_unread: false, five: None }
}

pub(super) fn plain(rate: f64) -> Mover {
    Mover { class: Class::Plain, rate, tokens: None, fable: None }
}

fn fable(rate: f64, a: f64) -> Mover {
    Mover { class: Class::Restricted, rate, tokens: None, fable: Some(a) }
}

/// Nine of the ten panes today's rule wanted on P11 within a minute of
/// its first reading, at the speeds it gave them then (`would_move` of
/// 22:24:25Z to 22:40:27Z); the tenth, 479 at 0.036 an hour of Fable,
/// spends any account's Fable window within a day and moves for that
/// alone.  Each account they start on lasts its panes past the longest
/// stay, and its other panes (`BACKGROUND`) use up its week and its Fable
/// window by their renewals, so no pane is kept there by a lapse.
fn movers() -> Vec<(Mover, u8)> {
    vec![
        (fable(0.0285, 0.0113), 1),
        (plain(0.00408), 2),
        (plain(0.00177), 4),
        (plain(0.00746), 5),
        (plain(0.00216), 4),
        (plain(0.00143), 1),
        (fable(0.0144, 0.0144), 3),
        (plain(0.00188), 4),
        (plain(0.01614), 3),
    ]
}

/// What the other panes on each starting account use an hour.
pub(super) const BACKGROUND: Load = Load { restricted: 0.0034, plain: 0.007 };

fn homes(p11: Quant) -> Vec<Quant> {
    vec![home(1), home(2), home(3), home(4), home(5), p11]
}

pub(super) fn rest_kind() -> Kind {
    Kind::Rest {
        keeper: false,
        since_move_h: Some(12.0),
        left: Vec::new(),
        band_last_hour: 0,
        demand: 0.0,
        stale_feed: false,
        speed_known: true,
        keeps_restricted: false,
        moves_week: 0,
    }
}

/// Every pass, the first resting pane today's objective moves is moved,
/// as the shell moves one a pass; until a pass moves none.  The moves of
/// each pass, and the panes where they end.
fn passes(accounts: &[Quant], mut panes: Vec<(Mover, u8)>) -> (Vec<(usize, u8)>, Vec<(Mover, u8)>) {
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
        let go = panes.iter().enumerate().find_map(|(i, (m, on))| {
            let (to, why) = decide(accounts, &loads, *m, *on, Some(KAPPA_FABLE), &rest_kind(), 0, &PARAMS)?;
            assert!(why.by_waste(), "{why:?}");
            Some((i, to))
        });
        let Some((i, to)) = go else { break };
        panes[i].1 = to;
        moved.push((pass, to));
    }
    (moved, panes)
}

fn load_on(panes: &[(Mover, u8)], id: u8) -> f64 {
    panes.iter().filter(|(_, on)| *on == id).map(|(m, _)| m.rate).sum()
}

/// A window caps what each five hours serve, and a window read spent
/// refuses the panes there until it renews.
#[test]
fn alloc_waste_five_hour_window_bounds_what_an_account_uses_before_it_renews() {
    let serves = super::room::FIVE_HOUR_SPENT * FIVE_FULL;
    // 0.1 an hour on P11 till its week renews: each of its three windows
    // serves 0.98 of its 0.29 and no more, so 1 - 3 * 0.284 lapses; the
    // first reads spent 2.84 h on
    let o = forecast(&p11(Some(P11_FIVE)), &Load { restricted: 0.0, plain: 0.1 }, None, Some(KAPPA_FABLE), P11_T);
    assert!((o.w7 - (1.0 - 3.0 * serves)).abs() < 1e-9, "{o:?}");
    let out = o.out_plain.expect("a spent window refuses");
    assert!((out - serves / 0.1).abs() < 1e-9 && o.out_restricted == o.out_plain, "{o:?}");
    // without the window the same speed spends the week before it renews
    let o = forecast(&p11(None), &Load { restricted: 0.0, plain: 0.1 }, None, Some(KAPPA_FABLE), P11_T);
    assert!(o.w7.abs() < 1e-9 && o.out_plain.is_some(), "{o:?}");
    // a window read as renewed runs full from now: a pane at 0.1 an hour
    // uses that window until it reads spent and is refused then
    let renewed = Quant { five: Some(FiveHour { left: 0.0, renews_h: 0.0, full: FIVE_FULL }), ..p11(None) };
    let o = forecast(&renewed, &Load::default(), Some((plain(0.1), 5.0)), Some(KAPPA_FABLE), 5.0);
    assert!((o.extra_used - serves).abs() < 1e-9 && o.out_plain.is_some_and(|h| (h - serves / 0.1).abs() < 1e-9), "{o:?}");
}

/// A load that cannot spend a full window in five hours never meets the
/// cap after the window first renews, however long the span; one that can
/// meets it at every renewal.
#[test]
fn alloc_waste_five_hour_window_out_of_a_loads_reach_changes_nothing_after_it_renews() {
    let light = Load { restricted: 0.01, plain: 0.03 };
    let span = 3.0 * 168.0;
    let none = forecast(&p11(None), &light, Some((plain(0.01), 30.0)), Some(KAPPA_FABLE), span);
    let full = FiveHour { left: FIVE_FULL, renews_h: 2.0, full: FIVE_FULL };
    let windowed = forecast(&p11(Some(full)), &light, Some((plain(0.01), 30.0)), Some(KAPPA_FABLE), span);
    for (a, b) in [(none.w7, windowed.w7), (none.wf, windowed.wf), (none.extra_used, windowed.extra_used)] {
        assert!((a - b).abs() < 1e-9, "{none:?} against {windowed:?}");
    }
    assert_eq!((none.out_plain.is_some(), none.out_restricted.is_some()), (windowed.out_plain.is_some(), windowed.out_restricted.is_some()));
    // 0.07 an hour brings a window to spent in about 4.1 h: the first of
    // the two windows of a ten-hour week serves 0.98 of its 0.29, and the
    // extra pane refused there leaves, so the second serves 0.05 an hour
    let serves = super::room::FIVE_HOUR_SPENT * FIVE_FULL;
    let q = Quant { t: 10.0, tf: 10.0, five: Some(FiveHour { left: FIVE_FULL, renews_h: 5.0, full: FIVE_FULL }), ..p11(None) };
    let o = forecast(&q, &Load { restricted: 0.0, plain: 0.05 }, Some((plain(0.02), 10.0)), Some(KAPPA_FABLE), 10.0);
    assert!((o.w7 - (1.0 - serves - 5.0 * 0.05)).abs() < 1e-9, "{o:?}");
    assert!(o.out_plain.is_some_and(|h| (h - serves / 0.07).abs() < 1e-9), "{o:?}");
}

/// The rate a window is out of reach of counts every class on the
/// account and the extra pane: 0.05 an hour of the restricted model and
/// a pane of 0.02 bring a window to spent in about 4.1 h, though the
/// plain part alone never could.
#[test]
fn alloc_waste_five_hour_window_reach_counts_the_restricted_load() {
    let serves = super::room::FIVE_HOUR_SPENT * FIVE_FULL;
    let q = Quant { t: 10.0, tf: 10.0, five: Some(FiveHour { left: FIVE_FULL, renews_h: 5.0, full: FIVE_FULL }), ..p11(None) };
    let o = forecast(&q, &Load { restricted: 0.05, plain: 0.0 }, Some((plain(0.02), 10.0)), Some(KAPPA_FABLE), 10.0);
    assert!((o.w7 - (1.0 - serves - 5.0 * 0.05)).abs() < 1e-9, "{o:?}");
}

/// Either side of a window's fill: just above it each of the three
/// windows of a fifteen-hour week serves 0.98 of its 0.29 and the rest
/// lapses; just below it the windows change nothing.
#[test]
fn alloc_waste_five_hour_window_reach_turns_at_a_full_window_in_five_hours() {
    let window = FiveHour { left: FIVE_FULL, renews_h: 5.0, full: FIVE_FULL };
    let q = Quant { t: 15.0, tf: 15.0, five: Some(window), ..p11(None) };
    let fill = FIVE_FULL / FIVE_H;
    let above = forecast(&q, &Load { restricted: 0.0, plain: fill + 0.002 }, None, Some(KAPPA_FABLE), 15.0);
    assert!((above.w7 - (1.0 - 3.0 * super::room::FIVE_HOUR_SPENT * FIVE_FULL)).abs() < 1e-9, "{above:?}");
    let below = Load { restricted: 0.0, plain: fill - 0.002 };
    let (o, none) = (forecast(&q, &below, None, Some(KAPPA_FABLE), 15.0), forecast(&Quant { five: None, ..q.clone() }, &below, None, Some(KAPPA_FABLE), 15.0));
    assert!((o.w7 - none.w7).abs() < 1e-9 && (o.w7 - (1.0 - 15.0 * below.plain)).abs() < 1e-9, "{o:?} against {none:?}");
    // the predicate itself, at the margin: a rate that brings a full window
    // to spent to within `EPS` in five hours still counts as reaching it
    let serves = super::room::FIVE_HOUR_SPENT * FIVE_FULL;
    let edge = (serves - EPS) / FIVE_H;
    assert_eq!(edge * FIVE_H, serves - EPS);
    assert!(!window.out_of_reach(edge) && !window.out_of_reach(fill));
    assert!(window.out_of_reach((serves - 1.5 * EPS) / FIVE_H));
}

/// P11's shape: renewing in 13.6 h, a five-hour window, empty.  Today's
/// objective fills it from the first pass where the panes rest, and stops
/// once its windows are used: one pane more than that would use nothing
/// P11 would otherwise lapse.
#[test]
fn alloc_waste_p11_is_filled_from_the_first_idle_pass_up_to_its_windows() {
    let accounts = homes(p11(Some(P11_FIVE)));
    let (moved, panes) = passes(&accounts, movers());
    assert_eq!(moved.first(), Some(&(0, 11)), "the first pass sends a pane to P11: {moved:?}");
    assert!(moved.iter().all(|(_, to)| *to == 11), "{moved:?}");
    let on = load_on(&panes, 11);
    let fill = FIVE_FULL / 5.0;
    // filled: no pane left behind would fit under a window's fill
    let left: Vec<f64> = panes.iter().filter(|(_, on)| *on != 11).map(|(m, _)| m.rate).collect();
    assert!(left.iter().all(|r| on + r > fill), "P11 at {on} an hour, fill {fill}, left behind {left:?}: {moved:?}");
    // and not past them: without its last pane P11 would still use less
    // than the most its shortest window before the renewal lets it
    let last = panes.iter().filter(|(_, on)| *on == 11).map(|(m, _)| m.rate).fold(0.0, f64::max);
    let shortest = FIVE_FULL / (P11_T - P11_FIVE.renews_h - 5.0);
    assert!(on - last < shortest, "P11 overfilled: {on} an hour, fill {fill}: {moved:?}");
    assert!(panes.iter().any(|(_, on)| *on != 11), "some pane is left where it was: {moved:?}");
    // without the window P11 reads as able to take every one of them
    let free = homes(p11(None));
    let (unbounded, _) = passes(&free, movers());
    assert!(unbounded.len() > moved.len(), "capped {} free {}", moved.len(), unbounded.len());
}

/// Two stocks the same size lapsing at the same hour: the one a window
/// rations goes first, whatever the order or number of the accounts.
#[test]
fn alloc_waste_rate_limited_stock_ranks_ahead_of_an_unlimited_one_lapsing_with_it() {
    let unlimited = Quant { id: 3, ..p11(None) };
    let accounts = vec![unlimited.clone(), p11(Some(P11_FIVE))];
    let loads = vec![Load::default(); 2];
    let new = Inputs { accounts: accounts.clone(), b_f: 0.0, b_n: 0.0, kappa: Some(KAPPA_FABLE), loads: loads.clone(), mover: plain(0.0087), here: 0, kind: Kind::New { horizon_h: MUST_LAST_H } };
    assert_eq!(pick(&new.accounts, &new.loads, new.mover, None, new.kappa, MUST_LAST_H, &PARAMS, |_| true), Some(11));
    assert!(p11(Some(P11_FIVE)).slack_h(Class::Plain) < unlimited.slack_h(Class::Plain));
    // the window and its renewal survive the logged line
    let back = Inputs::decode(&new.encode()).unwrap();
    assert_eq!(back.accounts, accounts);
}

/// The owner's placement once P11 is full to its windows: a resting pane
/// there stays, though another account will lapse a share days from now,
/// while P11 still has a window's room for it.
#[test]
fn alloc_waste_a_full_p11_keeps_its_panes_while_its_window_has_room() {
    let fill = FIVE_FULL / 5.0;
    // P10 at 23:11Z: 0.12 of its week left, 131.8 h from its renewal, empty
    let p10 = Quant { id: 10, r: 0.12, f: KAPPA_FABLE * 0.78, t: 131.8, tf: 131.8, open: true, stale: false, window_unread: false, five: None };
    let m = plain(0.0087);
    // P11 with its panes using just under a window an hour, one of them `m`
    let accounts = vec![p10, p11(Some(P11_FIVE))];
    let loads = vec![Load::default(), Load { restricted: 0.0, plain: fill - 0.002 }];
    assert_eq!(decide(&accounts, &loads, m, 11, Some(KAPPA_FABLE), &rest_kind(), 0, &PARAMS), None);
}

/// What a window carries until the week renews: the running window over
/// what is left of it, then a full one over each five hours, a renewal
/// already passed being a full window from now; each window only until
/// it reads spent, when the account turns its panes away.
#[test]
fn alloc_waste_five_hour_windows_carry_a_steady_speed_until_the_renewal() {
    let serves = super::room::FIVE_HOUR_SPENT * FIVE_FULL;
    // 0.98 of 0.29 over the first 4.926 h, then over five hours
    assert!(P11_FIVE.carries(serves / FIVE_H, P11_T));
    assert!(!P11_FIVE.carries(serves / FIVE_H + 1e-4, P11_T));
    // the last 2% of a window serves no one
    assert!(!P11_FIVE.carries(FIVE_FULL / FIVE_H, P11_T));
    // a week renewing inside the running window needs only that window
    assert!(P11_FIVE.carries(serves / 4.0, 4.0) && !P11_FIVE.carries(serves / 3.9, 4.0));
    // a last window cut short by the renewal carries more an hour
    let late = FiveHour { left: FIVE_FULL, renews_h: 0.5, full: FIVE_FULL };
    assert!(late.carries(serves / 2.0, 2.5) && !late.carries(serves / 2.0, 6.0));
    let renewed = FiveHour { left: 0.0, renews_h: 0.0, full: FIVE_FULL };
    assert!(renewed.carries(serves / FIVE_H, 100.0) && !renewed.carries(FIVE_FULL / FIVE_H, 100.0));
}

#[test]
fn alloc_waste_a_stale_window_reading_is_carried_to_the_end_of_a_full_window_from_now() {
    // read four hours ago: a full window runs from now and ends in five
    // hours, so a week renewing in half an hour still needs all of it
    let stale = FiveHour { left: 0.0, renews_h: -4.0, full: FIVE_FULL };
    assert!((stale.end_of_window_at(0.5) - FIVE_H).abs() < EPS);
    assert!((stale.end_of_window_at(6.0) - 2.0 * FIVE_H).abs() < EPS);
    let serves = super::room::FIVE_HOUR_SPENT * FIVE_FULL;
    let q = Quant { t: 0.5, tf: 0.5, five: Some(stale), ..p11(None) };
    let at = |rate: f64| super::waste::carried(&q, &Load::default(), plain(rate));
    assert!(at(serves / FIVE_H - 1e-4) && !at(0.1));
}

fn windowed(left: f64, renews_h: f64) -> Quant {
    Quant { five: Some(FiveHour { left, renews_h, full: FIVE_FULL }), ..home(7) }
}

/// The forecast reads an account shut once its five-hour window reads
/// spent, as Claude's callers do, and not while the window has room.
#[test]
fn alloc_waste_forecast_refuses_once_the_five_hour_window_reads_spent() {
    let load = Load { restricted: 0.0, plain: 0.001 };
    let unserved = (1.0 - super::room::FIVE_HOUR_SPENT) * FIVE_FULL;
    let spent = forecast(&windowed(unserved, 3.0), &load, None, Some(KAPPA_FABLE), 2.0);
    assert_eq!((spent.out_plain, spent.out_restricted), (Some(0.0), Some(0.0)));
    let room = forecast(&windowed(unserved + 0.05, 3.0), &load, None, Some(KAPPA_FABLE), 2.0);
    assert_eq!((room.out_plain, room.out_restricted), (None, None));
}

/// A renewed window serves a full one less the part above spent: half a
/// window left renewing in an hour, used at a full window per five
/// hours, renews with 0.28 of it unused and then reads spent 4.9 h on.
#[test]
fn alloc_waste_forecast_renews_the_window_to_full_less_its_unserved_part() {
    let load = Load { restricted: 0.0, plain: FIVE_FULL / FIVE_H };
    let o = forecast(&windowed(FIVE_FULL / 2.0, 1.0), &load, None, Some(KAPPA_FABLE), 10.0);
    let out = o.out_plain.expect("the renewed window is spent within the span");
    assert!((out - 5.9).abs() < 1e-9, "{out}");
    assert_eq!(o.out_restricted, o.out_plain);
}
