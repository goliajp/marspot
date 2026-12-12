//! The model's small worlds (its sections 6.5 and 8.3) on the simulator,
//! one assertion each, under both policies where the assertion is the
//! model's for both, under the planner where it is the planner's.

use super::acct::KAPPA;
use super::script::{Quota, WindowInit, CreditInit, PaneScript, Script, Turn};
use super::*;

const H: i64 = 3600;

/// An account: id, week, window (weeks), hours to its renewal.
type A = (u8, f64, f64, i64);
/// A pane: account, Fable main, `[Fable, other]` weeks an hour, attended.
type P = (u8, bool, [f64; 2], bool);

/// Panes busy fifty minutes of every hour for `hours`.
fn world(accts: &[A], panes: &[P], hours: i64) -> Script {
    let end = hours * H;
    let fleet = [panes.iter().map(|p| p.2[0]).sum(), panes.iter().map(|p| p.2[1]).sum()];
    let windowed = accts.iter().map(|a| WindowInit { id: a.0, w: a.1, v: a.2, renew: vec![a.3 * H] }).collect();
    let panes = panes
        .iter()
        .enumerate()
        .map(|(k, p)| {
            let turns = (0..hours).map(|h| Turn { at: h * H + 300 + 60 * k as i64, until: h * H + 3300 + 60 * k as i64, rate: p.2, attended: p.3, rest: false }).filter(|t| t.until < end).collect();
            PaneScript { sid: k as u64 + 1, quota: Quota::Window, on: p.0, fable_main: p.1, born: 0, end, ctx: 200_000, ctx_per_week: 0.0, turns }
        })
        .collect();
    Script { end, windowed, credited: Vec::new(), panes, resets: Vec::new(), resets_per_day: [0.0; 2], samples: Vec::new(), hours: vec![fleet; hours as usize], origin: 0, desks: Default::default(), states: Default::default(), helpers: Default::default() }
}

fn go(s: &Script, policy: Kind) -> Outcome {
    let mut c = Config::new(s, policy, "small", 1);
    c.warmup = 0;
    run(&c)
}

fn both(s: &Script) -> [Outcome; 2] {
    [go(s, Kind::Today), go(s, Kind::Planner)]
}

fn switched_to(o: &Outcome) -> Vec<(u64, u8)> {
    o.log
        .iter()
        .filter(|l| l.1 == "sim.switch")
        .filter_map(|l| {
            let get = |k: &str| l.2.split(' ').find_map(|w| w.strip_prefix(k)?.strip_prefix('='));
            Some((get("sid")?.parse().ok()?, get("to")?.parse().ok()?))
        })
        .collect()
}

#[test]
fn sched_sim_small_world_no_fable_demand_charges_no_fable_lapse() {
    // four accounts whose Fable share and week differ, other models only
    let s = world(&[(1, 0.9, 0.1, 30), (2, 0.6, 0.5, 60), (3, 0.3, 0.3, 90), (4, 1.0, 0.0, 120)], &[(1, false, [0.0, 0.01], false), (2, false, [0.0, 0.01], false), (3, false, [0.0, 0.01], false)], 48);
    for o in both(&s) {
        assert_eq!(o.sum.lapse_f_charged, 0.0, "{:?}", o.sum);
    }
}

#[test]
fn sched_sim_small_world_only_fable_never_lands_on_a_spent_window() {
    let spent = [3u8, 4];
    let s = world(&[(1, 0.8, KAPPA, 100), (2, 0.8, KAPPA, 100), (3, 0.9, 0.0, 100), (4, 0.9, 0.0, 100)], &[(1, true, [0.02, 0.0], false), (2, true, [0.02, 0.0], false)], 24);
    for o in both(&s) {
        assert!(switched_to(&o).iter().all(|(_, to)| !spent.contains(to)), "{:?}", switched_to(&o));
    }
}

#[test]
fn sched_sim_small_world_demand_a_third_of_supply_moves_nothing() {
    let s = world(&[(1, 1.0, KAPPA, 100), (2, 1.0, KAPPA, 100), (3, 1.0, KAPPA, 100)], &[(1, false, [0.002, 0.002], false), (2, false, [0.0, 0.003], false), (3, true, [0.003, 0.0], false)], 48);
    for o in both(&s) {
        assert_eq!((o.sum.switches, o.sum.refusals), (0, 0), "{:?}", switched_to(&o));
    }
}

/// The model has the pane switch once before its account runs out.  The
/// planner on develop plans no switch here: averting the refusal saves
/// no money (the refusal rewrites the same context) and its stall, a
/// quarter hour less a switch's, is under the planner's least stall gain
/// (`MIN_GAIN_EFF`); the pane is refused at the run-out and goes where
/// today's rule's `Out` says.  The model's planner (J, M3) is not on develop.
#[test]
fn sched_sim_small_world_one_account_short_of_its_renewal_switches_once_before_it_runs_out() {
    // pane 1's account holds 6 hours of it and renews in 60; the others are slack
    let s = world(&[(1, 0.05, 0.05, 60), (2, 1.0, KAPPA, 100), (3, 1.0, KAPPA, 100)], &[(1, false, [0.0, 0.01], false), (2, false, [0.0, 0.003], false)], 24);
    let o = go(&s, Kind::Planner);
    assert_eq!((o.sum.switches, o.sum.refusals), (0, 1), "{:?}", o.log);
}

#[test]
fn sched_sim_small_world_demand_twice_supply_lapses_no_week() {
    let accts: Vec<A> = (1..=4).map(|k| (k, 0.05, 0.025, 30)).collect();
    let panes: Vec<P> = (0..8).map(|k| ((k % 4) as u8 + 1, false, [0.0, 0.01], k < 2)).collect();
    let s = world(&accts, &panes, 24);
    for o in both(&s) {
        assert_eq!(o.sum.lapse_w_charged, 0.0, "{:?}", o.sum);
    }
}

#[test]
fn sched_sim_small_world_one_account_never_switches() {
    let s = world(&[(1, 0.05, 0.01, 30)], &[(1, true, [0.01, 0.0], true), (1, false, [0.0, 0.01], false)], 24);
    for o in both(&s) {
        assert_eq!(o.sum.switches, 0);
    }
}

/// The model places three new panes by their Fable share; the simulator
/// has no placement (each pane is born where its script says), so here
/// each starts on the wrong account and the policy may move it.  The
/// mixed pane goes to the account with both, and the plain pane stays
/// where it was born, which is what the model asks when demand is far
/// below supply (no switch is worth its cost).  The model sends the
/// Fable pane to the account with only Fable left; here it is refused on
/// the account with no Fable window at its first turn, while younger
/// than the half hour a pane needs to be planned at pane level (as in
/// the shell), and goes where today's rule's `Out` sends it: the account
/// with both.
#[test]
fn sched_sim_small_world_three_panes_sit_by_their_fable_share() {
    // pure Fable on the no-other account, mixed on the both, other on the
    // no-Fable one: each starts on the wrong one
    let s = world(&[(1, KAPPA, KAPPA, 100), (2, 1.0, KAPPA, 100), (3, 0.5, 0.0, 100)], &[(3, true, [0.004, 0.0], false), (1, false, [0.002, 0.002], false), (2, false, [0.0, 0.004], false)], 24);
    let o = go(&s, Kind::Planner);
    let at: Vec<(u64, u8)> = (1..=3).map(|sid| (sid, switched_to(&o).iter().rev().find(|x| x.0 == sid).map_or([3, 1, 2][sid as usize - 1], |x| x.1))).collect();
    assert_eq!(at, vec![(1, 2), (2, 2), (3, 2)], "{:?}", switched_to(&o));
    assert!(o.log.iter().any(|l| l.1 == "sim.switch" && l.2 == "sid=1 to=2 why=out"), "{:?}", o.log);
}

/// The model keeps the last Fable pane on its account to the deadline
/// and switches it unrefused.  The planner on develop stays, as the model
/// asks, but switches no earlier than the refusal, for the reason given
/// for the account short of its renewal above.
#[test]
fn sched_sim_small_world_the_last_fable_pane_stays_until_its_deadline_unrefused() {
    let s = world(&[(1, 0.05, 0.05, 100), (2, 1.0, KAPPA, 100)], &[(1, true, [0.01, 0.0], false)], 24);
    let o = go(&s, Kind::Planner);
    assert_eq!((o.sum.switches, o.sum.refusals), (0, 1), "{:?}", o.log);
}

#[test]
fn sched_sim_small_world_credits_move_off_a_spent_week_and_pays_almost_nothing() {
    let mut s = world(&[(1, 1.0, KAPPA, 100)], &[], 24);
    s.credited = vec![CreditInit { id: 1, w: 0.0, renew: 100 * H, lots: vec![(1e5, 1000 * H)] }, CreditInit { id: 2, w: 0.9, renew: 100 * H, lots: vec![(1e5, 1000 * H)] }];
    let turns = (0..24).map(|h| Turn { at: h * H, until: (h + 1) * H, rate: [0.0, 0.01], attended: false, rest: false }).collect();
    s.panes.push(PaneScript { sid: 50, quota: Quota::Credits, on: 1, fable_main: false, born: 0, end: 24 * H, ctx: 0, ctx_per_week: 0.0, turns });
    for o in both(&s) {
        assert!(o.sum.credits < 0.001, "at most one reading's use paid: {:?}", o.sum);
    }
}

#[test]
fn sched_sim_v5_moves_other_work_off_room_fable_needs() {
    // two accounts renewing together, Fable short: one past the 50% split
    // holds two Fable panes and an other-model pane, the other has room
    // only other models can use
    let s = world(&[(1, 0.3, 0.5, 150), (2, 0.8, 0.5, 150)], &[(1, true, [0.006, 0.0], false), (1, true, [0.006, 0.0], false), (1, false, [0.0, 0.004], false)], 24);
    let o = go(&s, Kind::V5);
    assert!(switched_to(&o).contains(&(3, 2)), "{:?}", o.log.iter().filter(|l| l.1.starts_with("sim.")).collect::<Vec<_>>());
    assert!(o.log.iter().any(|l| l.1 == "sim.value"));
    assert_eq!(go(&s, Kind::V5).digest, o.digest);
}

/// Accounts come and go while the run goes on: P10, logged in at hour
/// six, takes no pane before it; P1, logged out at hour twenty-four,
/// takes none after and its panes leave it.
#[test]
fn sched_sim_accounts_come_and_go_during_the_run() {
    let s = world(&[(1, 0.6, 0.0, 200), (2, 0.3, 0.0, 200), (10, 1.0, KAPPA, 200)], &[(1, false, [0.0, 0.01], false), (1, false, [0.0, 0.01], false), (2, false, [0.0, 0.01], false)], 48);
    let roster = [(6 * H, 10, true), (24 * H, 1, false)];
    for policy in [Kind::Today, Kind::Planner] {
        let mut c = Config::new(&s, policy, "small", 1);
        (c.warmup, c.roster) = (0, &roster);
        let o = run(&c);
        let get = |l: &str, k: &str| l.split(' ').find_map(|w| w.strip_prefix(k)?.strip_prefix('='))?.parse::<u64>().ok();
        let moves: Vec<(i64, u64, u8)> = o.log.iter().filter(|l| l.1 == "sim.switch").filter_map(|l| Some((l.0, get(&l.2, "sid")?, get(&l.2, "to")? as u8))).collect();
        assert!(moves.iter().all(|&(t, _, to)| to != 10 || t >= 6 * H), "{policy:?}: P10 before it came: {moves:?}");
        assert!(moves.iter().all(|&(t, _, to)| to != 1 || t < 24 * H), "{policy:?}: P1 after it went: {moves:?}");
        // where each pane is, from where the script puts it and the moves made
        let at = |until: i64| {
            let mut on: Vec<(u64, u8)> = vec![(1, 1), (2, 1), (3, 2)];
            for &(_, sid, to) in moves.iter().filter(|m| m.0 <= until) {
                on.iter_mut().filter(|p| p.0 == sid).for_each(|p| p.1 = to);
            }
            on
        };
        let left_on_one: Vec<u64> = at(24 * H - 1).iter().filter(|p| p.1 == 1).map(|p| p.0).collect();
        assert!(!left_on_one.is_empty(), "{policy:?}: some pane is on P1 when it goes: {moves:?}");
        for sid in left_on_one {
            assert!(moves.iter().any(|&(t, s, to)| s == sid && t >= 24 * H && to != 1), "{policy:?}: pane {sid} moves away from P1: {moves:?}");
        }
        assert!(at(48 * H).iter().all(|p| p.1 != 1), "{policy:?}: no pane is left on P1: {moves:?}");
    }
}

/// The accounts change the way the owner's do: nine at the start, a
/// tenth logged in at hour six, P5 from the middle removed at hour
/// twelve, three more at hour eighteen for twelve.  Under every policy
/// no pane goes to an account before it came or to P5 after it went,
/// the panes on P5 leave it, and the new accounts take work.
#[test]
fn sched_sim_nine_accounts_grow_to_ten_lose_one_and_grow_to_twelve() {
    let accts: Vec<A> = (1..=13u8).map(|id| (id, if id <= 9 { 0.5 } else { 1.0 }, KAPPA, 200)).collect();
    let panes: Vec<P> = (1..=9u8).flat_map(|id| [(id, false, [0.0, 0.02], false), (id, false, [0.0, 0.02], false)]).collect();
    let s = world(&accts, &panes, 36);
    let roster = [(6 * H, 10, true), (12 * H, 5, false), (18 * H, 11, true), (18 * H, 12, true), (18 * H, 13, true)];
    let came = |to: u8| match to {
        10 => 6 * H,
        11..=13 => 18 * H,
        _ => 0,
    };
    for policy in [Kind::Today, Kind::Planner, Kind::V5] {
        let mut c = Config::new(&s, policy, "small", 1);
        (c.warmup, c.roster) = (0, &roster);
        let o = run(&c);
        let get = |l: &str, k: &str| l.split(' ').find_map(|w| w.strip_prefix(k)?.strip_prefix('='))?.parse::<u64>().ok();
        let moves: Vec<(i64, u64, u8)> = o.log.iter().filter(|l| l.1 == "sim.switch").filter_map(|l| Some((l.0, get(&l.2, "sid")?, get(&l.2, "to")? as u8))).collect();
        assert!(moves.iter().all(|&(t, _, to)| t >= came(to)), "{policy:?}: an account before it came: {moves:?}");
        assert!(moves.iter().all(|&(t, _, to)| to != 5 || t < 12 * H), "{policy:?}: P5 after it went: {moves:?}");
        let on = |until: i64| {
            let mut on: Vec<(u64, u8)> = panes.iter().enumerate().map(|(k, p)| (k as u64 + 1, p.0)).collect();
            for &(_, sid, to) in moves.iter().filter(|m| m.0 <= until) {
                on.iter_mut().filter(|p| p.0 == sid).for_each(|p| p.1 = to);
            }
            on
        };
        assert!(on(36 * H).iter().all(|p| p.1 != 5), "{policy:?}: a pane is left on P5: {moves:?}");
        assert!(moves.iter().any(|&(_, _, to)| to >= 10), "{policy:?}: no new account took work: {moves:?}");
    }
}
