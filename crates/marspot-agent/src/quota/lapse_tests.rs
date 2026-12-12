//! A move onto lapsing week priced against the restart: the hour a turn
//! must have run, the week saved against the rewrite and the cut turn,
//! the five-hour windows that cap it, its inputs read back.

use super::*;
use crate::quota::replay::{Inputs, Rule, replay};
use crate::quota::waste::{self, PARAMS, decide};
use crate::quota::{FIVE_FULL, FiveHour, KAPPA_FABLE};

/// The account the pane works on: its week lasts its panes for days.
fn home() -> Quant {
    Quant { id: 5, r: 0.57, f: KAPPA_FABLE, t: 163.0, tf: 163.0, open: true, stale: false, window_unread: false, five: None }
}

/// The account whose week renews in five hours with `r` of it left.
fn lapsing(r: f64, five: Option<FiveHour>) -> Quant {
    Quant { id: 11, r, f: KAPPA_FABLE, t: 5.0, tf: 5.0, open: true, stale: false, window_unread: false, five }
}

fn plain(rate: f64, tokens: Option<u64>) -> Mover {
    Mover { class: Class::Plain, rate, tokens, fable: Some(0.0) }
}

fn busy(h: f64) -> Kind {
    Kind::Busy { since_boundary_h: h, since_move_h: None, left: Vec::new(), band_last_hour: 0, stale_feed: false, keeps_restricted: false, moves_week: 0 }
}

/// The pane on P5 with others there keeping P5's week from lapsing.
fn on_home(target: Quant, m: Mover, kind: Kind) -> Inputs {
    let loads = vec![Load { restricted: 0.0, plain: 0.05 + m.rate }, Load::default()];
    Inputs { accounts: vec![home(), target], b_f: 0.0, b_n: 0.05 + m.rate, kappa: Some(KAPPA_FABLE), loads, mover: m, here: 5, kind }
}

fn decided(i: &Inputs) -> Option<(u8, Why)> {
    decide(&i.accounts, &i.loads, i.mover, i.here, i.kappa, &i.kind, 0, &PARAMS)
}

#[test]
fn sched_lapse_working_moves_only_after_an_hour_without_a_turn_end() {
    let m = plain(0.02, Some(100_000));
    assert_eq!(decided(&on_home(lapsing(0.3, None), m, busy(1.2))), Some((11, Why::LapseWorking)));
    assert_eq!(decided(&on_home(lapsing(0.3, None), m, busy(0.9))), None);
    // the cooldown, the weekly count and a stale feed hold it as they hold a resting move
    let held = |k: Kind| decided(&on_home(lapsing(0.3, None), m, k));
    let Kind::Busy { since_boundary_h, left, band_last_hour, keeps_restricted, .. } = busy(2.0) else { unreachable!() };
    assert_eq!(held(Kind::Busy { since_boundary_h, since_move_h: Some(1.0), left: left.clone(), band_last_hour, stale_feed: false, keeps_restricted, moves_week: 0 }), None);
    assert_eq!(held(Kind::Busy { since_boundary_h, since_move_h: None, left: left.clone(), band_last_hour, stale_feed: true, keeps_restricted, moves_week: 0 }), None);
    assert_eq!(held(Kind::Busy { since_boundary_h, since_move_h: None, left, band_last_hour, stale_feed: false, keeps_restricted, moves_week: 6 }), None);
}

/// What moving the pane of `i` to P11 saves, weeks.
fn value(i: &Inputs) -> f64 {
    let pos = |id: u8| i.accounts.iter().position(|q| q.id == id).unwrap();
    let mut others = i.loads.clone();
    others[pos(i.here)].add_mover(i.mover, -1.0);
    saved(&i.accounts, &others, i.mover, pos(i.here), pos(11), i.kappa)
}

#[test]
fn sched_lapse_moves_only_when_the_week_saved_beats_the_restart() {
    // the pane uses P11's lapsing week until it renews, and stays there
    // past it as long as a placed pane is assumed to stay
    let m = plain(0.02, None);
    let v = value(&on_home(lapsing(0.3, None), m, busy(2.0)));
    assert!(v > 0.1, "{v}");
    let cut = crate::sched::drive::input::in_flight([m.a(), m.b()]);
    let rewrite = waste::switch_cost(Class::Plain, None);
    assert!((cost(m, true) - rewrite - cut).abs() < 1e-12 && (cost(m, false) - rewrite).abs() < 1e-12);
    // a context whose rewrite costs the value less `gap`
    let ctx = |gap: f64| plain(0.02, Some(((v - gap) / rewrite * waste::SWITCH_TOKENS) as u64));
    // between the rewrite and the rewrite with the turn it cuts
    let i = on_home(lapsing(0.3, None), ctx(cut / 2.0), busy(2.0));
    assert!(pays(&i, 11, false) && !pays(&i, 11, true));
    assert_eq!(decided(&i), None);
    let i = on_home(lapsing(0.3, None), ctx(2.0 * cut), busy(2.0));
    assert!(pays(&i, 11, true));
    assert_eq!(decided(&i), Some((11, Why::LapseWorking)));
    // nothing lapses there: no move onto lapsing week
    assert_eq!(decided(&on_home(lapsing(0.0, None), m, busy(2.0))), None);
}

/// A pane whose own account would lapse without it saves there what it
/// would use there: moving it saves only the difference.
#[test]
fn sched_lapse_value_is_less_what_the_pane_s_own_account_lapses_without_it() {
    let m = plain(0.02, None);
    let i = on_home(lapsing(0.3, None), m, busy(2.0));
    let mut idle = i.clone();
    idle.loads[0] = Load { restricted: 0.0, plain: m.rate };
    idle.accounts[0] = Quant { r: 0.9, t: 30.0, tf: 30.0, ..home() };
    assert!(value(&idle) < value(&i), "{} against {}", value(&idle), value(&i));
}

#[test]
fn sched_lapse_value_stops_where_the_five_hour_windows_stop_carrying() {
    // a window spent by the panes already there carries no one more
    let full = FiveHour { left: 0.0, renews_h: 3.0, full: FIVE_FULL };
    let mut i = on_home(lapsing(0.3, Some(full)), plain(0.02, None), busy(2.0));
    i.loads[1] = Load { restricted: 0.0, plain: FIVE_FULL / 5.0 };
    assert_eq!(decided(&i), None);
    // what the window leaves the pane bounds what it saves, and a window
    // that cannot serve the pane's speed until it renews carries it not
    let short = FiveHour { left: 0.05, renews_h: 5.0, full: FIVE_FULL };
    let i = on_home(lapsing(0.3, Some(short)), plain(0.02, None), busy(2.0));
    assert!(value(&i) < value(&on_home(lapsing(0.3, None), plain(0.02, None), busy(2.0))));
    assert_eq!(decided(&i), None);
    let room = FiveHour { left: 0.2, renews_h: 5.0, full: FIVE_FULL };
    assert_eq!(decided(&on_home(lapsing(0.3, Some(room)), plain(0.02, None), busy(2.0))), Some((11, Why::LapseWorking)));
}

/// A pane that ended work to come stays past the target's renewal: the
/// window running then must carry it to its end, not only to the
/// renewal, or it is refused there and restarts again.
#[test]
fn sched_lapse_an_interrupting_move_needs_the_window_running_at_the_renewal_to_carry_it() {
    let w = FiveHour { left: 0.2, renews_h: 3.0, full: FIVE_FULL };
    let with_load = |there: f64, kind: Kind| {
        let mut i = on_home(lapsing(0.6, Some(w)), plain(0.02, None), kind);
        i.loads[1] = Load { restricted: 0.0, plain: there };
        i
    };
    // 0.062 an hour fits the windows until the renewal at five hours
    // (0.186 of 0.2, then 0.124 of a full one) but not the full one
    // running from three hours to eight (0.31 of 0.29)
    let tight = with_load(0.042, busy(2.0));
    assert!(w.carries(0.062, 5.0), "the windows carry it until the renewal");
    assert!(!waste::carried(&tight.accounts[1], &tight.loads[1], tight.mover));
    assert_eq!(decided(&tight), None);
    assert!(!pays(&tight, 11, false));
    let room = with_load(0.03, busy(2.0));
    assert_eq!(decided(&room), Some((11, Why::LapseWorking)));
    assert!(pays(&room, 11, true));
}

#[test]
fn sched_lapse_busy_inputs_read_back_and_old_readers_skip_them() {
    let i = on_home(lapsing(0.3, None), plain(0.02, Some(5000)), busy(1.5));
    let line = format!("{}{}", i.encode(), Rule::waste(0).words());
    assert!(line.contains(" kind=busy turn_h=1.5 "), "{line}");
    assert_eq!(Inputs::decode(&line), Some(i));
    assert_eq!(replay(&line), Some(Some((11, Why::LapseWorking))));
    // a reader that knows only the resting kind finds no keeper word and skips the line
    assert!(!line.contains("keeper="));
}

#[test]
fn sched_lapse_tags_agree_with_what_was_logged_before_them() {
    assert_eq!(Why::from_word("lapse"), Some(Why::LapseBoundary));
    assert_eq!(Why::from_word(crate::sched::drive::clock::EXEMPT_ORDER), Some(Why::Plan));
    for w in [Why::LapseBoundary, Why::LapseInflight, Why::LapseWorking] {
        assert_eq!(Why::from_word(w.word()), Some(w));
        assert!(w.lapse() && w.by_waste() && w.resting());
        assert!(w.agrees("waste") && w.agrees("lapse") && w.agrees("lapse-boundary") && w.agrees("lapse-inflight") && w.agrees("lapse-working"));
    }
    assert!(!Why::Waste.agrees("lapse-working") && !Why::Plan.agrees("lapse") && !Why::Out.agrees("lapse-inflight"));
    assert!(!Why::Waste.lapse());
}
