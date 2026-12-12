//! Five-hour windows on small made-up worlds.

use super::super::acct::KAPPA;
use super::super::script::{PaneScript, Quota, Script, Turn, WindowInit};
use super::super::{Config, Kind, Outcome, run};
use super::*;

const H: i64 = 3600;

/// Accounts with a whole week renewing in 100 hours; panes on `on` at
/// `rate` weeks an hour of other work, busy fifty minutes an hour.
fn world(accounts: &[u8], panes: &[(u8, f64)], hours: i64) -> Script {
    let end = hours * H;
    let windowed = accounts.iter().map(|&id| WindowInit { id, w: 1.0, v: KAPPA, renew: vec![100 * H] }).collect();
    let fleet = [0.0, panes.iter().map(|p| p.1).sum()];
    let panes = panes
        .iter()
        .enumerate()
        .map(|(k, &(on, rate))| {
            let turns = (0..hours).map(|h| Turn { at: h * H + 300, until: h * H + 3300, rate: [0.0, rate], attended: false, rest: false }).filter(|t| t.until < end).collect();
            PaneScript { sid: k as u64 + 1, quota: Quota::Window, on, fable_main: false, born: 0, end, ctx: 200_000, ctx_per_week: 0.0, turns }
        })
        .collect();
    Script { end, windowed, credited: Vec::new(), panes, resets: Vec::new(), resets_per_day: [0.0; 2], samples: Vec::new(), hours: vec![fleet; hours as usize], origin: 0, desks: Default::default(), states: Default::default(), helpers: Default::default() }
}

fn go(s: &Script, policy: Kind, five: Option<FiveWorld>) -> Outcome {
    let mut c = Config::new(s, policy, "small", 1);
    c.warmup = 0;
    c.five = five;
    run(&c)
}

const TINY: FiveWorld = FiveWorld { share: 1.0, full: 0.02 };

#[test]
fn sched_sim_five_a_world_gives_its_share_of_accounts_a_window() {
    let s = world(&[1, 2, 3, 4], &[], 1);
    let mut st = State::new(&s);
    init(&mut st, &of_world("5h").unwrap(), "5h", 7);
    assert_eq!(st.five.iter().flatten().count(), 2);
    assert!(st.five.iter().flatten().all(|a| a.left == FIVE_FULL && a.renew > 0 && a.renew <= FIVE_S));
    init(&mut st, &of_world("5h-tight").unwrap(), "5h-tight", 7);
    assert_eq!(st.five.iter().flatten().count(), 4);
    assert!(of_world("base").is_none());
}

#[test]
fn sched_sim_five_a_spent_window_serves_nothing_until_it_renews() {
    // one account, one pane asking twice what a window holds every five
    // hours: served a window each five hours, not the week's worth
    let s = world(&[1], &[(1, 0.01)], 24);
    let with = go(&s, Kind::Today, Some(TINY));
    let without = go(&s, Kind::Today, None);
    assert!(without.sum.used > 0.19, "{:?}", without.sum);
    assert!(with.sum.used > 0.06 && with.sum.used < 0.13, "{:?}", with.sum);
    assert!(with.sum.refusals >= 1 && without.sum.refusals == 0, "{:?} {:?}", with.sum, without.sum);
}

#[test]
fn sched_sim_five_every_policy_runs_a_five_hour_world_alike_twice() {
    let s = world(&[1, 2], &[(1, 0.01), (2, 0.004)], 24);
    for k in [Kind::Today, Kind::V5] {
        let (a, b) = (go(&s, k, Some(TINY)), go(&s, k, Some(TINY)));
        assert_eq!(a.digest, b.digest);
        assert!(a.sum.used > 0.0, "{:?}", a.sum);
    }
}

#[test]
fn sched_sim_five_a_spent_window_is_the_only_reason_as_the_shell_reads_it() {
    let q = |f: f64| Quant { id: 1, r: 0.5, f, t: 50.0, tf: 50.0, open: false, stale: false, window_unread: false, five: None };
    let read = [(1, 0.99, 3600, FIVE_FULL)];
    assert!(plan(&read, &[q(0.2)], 0).get(1).unwrap().only);
    // its Fable window spent too: not the window alone, as in the shell
    assert!(!plan(&read, &[q(0.0)], 0).get(1).unwrap().only);
    assert!(!plan(&read, &[Quant { r: 0.0, ..q(0.2) }], 0).get(1).unwrap().only);
}

#[test]
fn sched_sim_five_the_engine_stops_serving_where_the_feed_reads_closed() {
    let s = world(&[1], &[], 1);
    let mut st = State::new(&s);
    st.five = vec![Some(Acct { left: 0.03 * FIVE_FULL, renew: FIVE_S, full: FIVE_FULL })];
    assert!(!spent(&st, 0) && give(&st, 0, 0.001 * FIVE_FULL) > 0.99);
    let closed = |st: &State| {
        let (mut q, mut e) = (vec![st.windowed[0].read(0, [0.0; 2])], vec![st.windowed[0].read_exact(0, [0.0; 2])]);
        read(st, 0, &mut q, &mut e);
        !q[0].open && !e[0].open
    };
    assert!(!closed(&st));
    // at the margin: refused and read closed alike
    st.five[0].as_mut().unwrap().left = 0.02 * FIVE_FULL;
    assert!(spent(&st, 0) && give(&st, 0, 0.01) == 0.0 && closed(&st));
}

#[test]
fn sched_sim_five_a_made_world_shows_its_windows_to_todays_rule() {
    // the 5h world's windows reach the readings as a record's do; the
    // accounts without one read none
    let s = world(&[1, 2, 3, 4], &[], 1);
    let mut st = State::new(&s);
    init(&mut st, &of_world("5h").unwrap(), "5h", 7);
    st.five.iter_mut().flatten().for_each(|a| a.left = 0.4 * a.full);
    let at = 600;
    let mut q: Vec<Quant> = st.windowed.iter().map(|a| a.read(at, [0.0; 2])).collect();
    let mut e = q.clone();
    read(&st, at, &mut q, &mut e);
    assert_eq!(q.iter().filter(|q| q.five.is_some()).count(), 2);
    for (q, a) in q.iter().zip(&st.five) {
        match a {
            Some(a) => {
                let w = q.five.unwrap();
                assert!(w.left == a.left && w.full == a.full && (w.renews_h - (a.renew - at) as f64 / 3600.0).abs() < 1e-12, "{w:?} {a:?}");
            }
            None => assert!(q.five.is_none()),
        }
    }
}
