//! The class plan at one set of readings: P1
//! 0% / 0% renewing in 120 h (W 100, V 50), P4 77% / 100% renewing in
//! 131.7 h (W 23, V 0), P5 94% / 89% in 95 h, P7 18% / 19% in 49 h; P2,
//! P3, P6 and P8 spent, renewing in 18, 2, 122 and 74 h.  Fleet demand
//! at the forecast's level, Fable 5.41 and other models 4.49 points an
//! hour, its band Fable 0.30 to 2.56 and other models 0.60 to 1.50.

use super::*;

pub(crate) const DEMAND: [f64; 2] = [0.0541, 0.0449];
pub(crate) const BAND: Band = Band { lo: [0.3, 0.6], hi: [2.56, 1.5] };

pub(crate) fn accounts() -> Vec<Quant> {
    let q = |id: u8, r: f64, f: f64, t: f64, open: bool| Quant { id, r, f, t, tf: t, open, stale: false, window_unread: false, five: None };
    vec![
        q(1, 1.0, 0.5, 120.0, true),
        q(2, 0.0, 0.0, 18.0, false),
        q(3, 0.0, 0.0, 2.0, false),
        q(4, 0.23, 0.0, 131.7, true),
        q(5, 0.06, 0.055, 95.0, true),
        q(6, 0.0, 0.0, 122.0, false),
        q(7, 0.82, 0.405, 49.0, true),
        q(8, 0.0, 0.0, 74.0, false),
    ]
}

pub(crate) fn scenarios_now() -> Scenarios {
    let a = accounts();
    let w = World { accounts: &a, window_full: crate::quota::KAPPA_FABLE, demand: DEMAND, prudent: DEMAND[0], buckets: &[], offers: &[], closures: &[], last_pi: None };
    scenarios(&w, BAND)
}

fn near(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6
}

/// The logged plan is reproduced (unserved demand per scenario within
/// five points), and the prices of P1 and P4 tie in every scenario: in
/// the low one nothing is short, in the other two every point serves
/// someone.  The low scenario lapses no week quota: P4 is drawn first,
/// as it expires first among what only other models use after P1, so
/// its 23 points are spent in every scenario at fleet level and its
/// capacity costs what P1's does.
#[test]
fn sched_level1_snapshot_prices_tie_p1_and_p4_in_every_scenario() {
    let s = scenarios_now();
    let logged = [[0.0, 0.0], [412.7, 238.5], [1829.7, 615.2]];
    for (e, u) in s.each.iter().zip(logged) {
        assert!((100.0 * e.unserved[0] - u[0]).abs() < 5.0 && (100.0 * e.unserved[1] - u[1]).abs() < 5.0, "{:?} against {u:?}", e.unserved);
    }
    assert!(s.each[0].renewal_lapse[0] < 1e-9, "the low scenario lapses no week: {:?}", s.each[0].renewal_lapse);
    let per = [[0.0, 0.0], [2.0, 1.0], [2.0, 1.0]];
    for a in [0, 3] {
        for (e, p) in s.each.iter().zip(per) {
            assert!(near(e.price[a].expect("open"), p) && near(e.now_price[a].expect("open"), p), "account {a}: {:?} {:?}", e.price[a], e.now_price[a]);
        }
        assert!(near(s.price[a].expect("open"), [1.4, 0.7]) && near(s.now_price[a].expect("open"), [1.4, 0.7]));
    }
    assert!(s.price[1].is_none() && s.now_price[1].is_none(), "a spent account has no price");
}

/// What lapses unused costs nothing to draw: P1 has 30 points of other
/// models' week renewing in 5 h against an hour's demand of one point,
/// and its renewal and P2 then fall short of that demand.  Drawing P1's
/// point now costs nothing in every scenario, since it lapses unused;
/// its point at the end of the pane horizon, after its renewal, serves
/// demand in the middle and high scenarios.
#[test]
fn sched_level1_a_point_that_lapses_unused_costs_nothing_to_draw_now() {
    let a = [Quant { id: 1, r: 0.3, f: 0.0, t: 5.0, tf: 5.0, open: true, stale: false, window_unread: false, five: None }, Quant { id: 2, r: 0.2, f: 0.0, t: 160.0, tf: 160.0, open: true, stale: false, window_unread: false, five: None }];
    let w = World { accounts: &a, window_full: crate::quota::KAPPA_FABLE, demand: [0.0, 0.01], prudent: 0.0, buckets: &[], offers: &[], closures: &[], last_pi: None };
    let s = scenarios(&w, Band::DEFAULT);
    assert!(near(s.now_price[0].expect("open"), [0.0, 0.0]), "{:?}", s.now_price[0]);
    assert!(near(s.price[0].expect("open"), [0.7, 0.7]), "{:?}", s.price[0]);
}
