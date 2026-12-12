//! What the scheduler costs, held to the budgets in `BUDGETS.md`: each
//! budget is three times the largest P95 measured on mini2, timed on the
//! core (the thread's CPU time) so that other jobs on the runner do not
//! count.

use marspot_agent::quota::choose::Mover;
use marspot_agent::quota::replay::{Inputs, Kind, Rule};
use marspot_agent::quota::waste::forecast;
use marspot_agent::quota::{Class, KAPPA_FABLE, Load, Quant};
use marspot_agent::sched::price::{Pool, pool};
use marspot_agent::sched::state::State;
use marspot_agent::sched::{POLICY, Terms, alloc, choose, level2, price};
use std::hint::black_box;
use std::time::{Duration, Instant};

#[path = "../../../tests/support/on_core.rs"]
mod on_core;
use on_core::OnCore;

mod gate;
use gate::{accounts, binding, five_hour, loads, p95, within};

/// One scan's decisions: 64 panes, 16 accounts priced, 8 candidates
/// each.  Budget per decision.
const DECIDE_BUDGET: Duration = Duration::from_nanos(6_267);

/// The candidates of one resting pane's account decision built from
/// the objective in force over 16 accounts.  Budget per decision.
const ALLOC_BUDGET: Duration = Duration::from_nanos(73_125);

/// What the scheduler remembers may not grow past this.
const STATE_CAP: usize = 64 * 1024;

#[test]
fn sched_decide_perf_gate() {
    let accounts = accounts(16);
    let loads = loads(16);
    let mut state = State::default();
    let mut cands = [(0u8, Terms::default()); 8];
    let mut scans = Vec::new();
    for round in 0..2000 {
        let t0 = OnCore::now();
        let pool: Pool = pool(&accounts, &loads);
        for (q, l) in accounts.iter().zip(&loads) {
            black_box(state.price(q.id, price(q, l, pool)));
        }
        for pane in 0..64u64 {
            for (k, c) in cands.iter_mut().enumerate() {
                let x = (pane as f64 * 7.0 + k as f64 * 3.0 + f64::from(round)) % 11.0;
                *c = (k as u8, Terms { money: x * 0.1, efficiency: x * 0.03, fairness: 0.0 });
            }
            let week = state.week_eff(1_800_000_000);
            let ch = choose(black_box(&cands), Some(Terms::default()), week, &POLICY);
            black_box(state.said(pane, u64::from(ch.action.unwrap_or(255)), 1_800_000_000 + i64::from(round)));
        }
        scans.push(t0.elapsed() / 64);
    }
    let p = p95(scans.split_off(100));
    println!("sched decide P95 per decision {p:?}, budget {DECIDE_BUDGET:?}");
    within("sched decide", p, DECIDE_BUDGET);
}

/// The same with four of the 16 accounts behind a five-hour window,
/// their loads too light to spend a full window: a forecast steps the
/// window's first renewal and no later one.  Budget per decision.
const ALLOC_FIVE_BUDGET: Duration = Duration::from_nanos(205_002);

/// The same windows with loads on them that spend a full window in under
/// five hours: each of their forecasts steps every renewal over its span.
/// Budget per decision.
const ALLOC_FIVE_BINDS_BUDGET: Duration = Duration::from_nanos(198_000);

/// The windows that bind against the windowless decision timed in the
/// same rounds: three times the largest ratio measured.
const ALLOC_FIVE_BINDS_RATIO: f64 = 8.64;
/// The pane every timed decision places, weeks an hour.
const MOVER_RATE: f64 = 0.004;

fn alloc_p95(accounts: Vec<Quant>) -> Duration {
    alloc_p95s(&[(accounts, loads(16))])[0]
}

/// The P95 per decision of each fleet, the fleets timed in turn within
/// every round so a spell of load on the host falls on all of them.
fn alloc_p95s(fleets: &[(Vec<Quant>, Vec<Load>)]) -> Vec<Duration> {
    let kind = Kind::Rest {
        keeper: false,
        since_move_h: None,
        left: Vec::new(),
        band_last_hour: 0,
        demand: 0.1,
        stale_feed: false,
        speed_known: true,
        keeps_restricted: false,
        moves_week: 0,
    };
    let mover = Mover { class: Class::Restricted, rate: MOVER_RATE, tokens: Some(300_000), fable: None };
    let inputs: Vec<Inputs> =
        fleets.iter().map(|(a, l)| Inputs { accounts: a.clone(), b_f: 0.02, b_n: 0.08, kappa: Some(KAPPA_FABLE), loads: l.clone(), mover, here: 3, kind: kind.clone() }).collect();
    let mut times = vec![Vec::new(); inputs.len()];
    for _ in 0..1000 {
        for (i, t) in inputs.iter().zip(&mut times) {
            let t0 = OnCore::now();
            black_box(alloc::decide(black_box(i), Rule::waste(0), &|_| true, 0.0, &POLICY));
            t.push(t0.elapsed());
        }
    }
    times.into_iter().map(|mut t| p95(t.split_off(50))).collect()
}

#[test]
fn sched_alloc_perf_gate() {
    let p = alloc_p95(accounts(16));
    println!("sched alloc P95 per decision {p:?}, budget {ALLOC_BUDGET:?}");
    within("sched alloc", p, ALLOC_BUDGET);
}

#[test]
fn sched_alloc_five_hour_perf_gate() {
    let a = five_hour(accounts(16));
    // the nearly spent window binds: the forecast runs a different week
    let (q, l) = (&a[0], &loads(1)[0]);
    let bare = Quant { five: None, ..q.clone() };
    assert_ne!(forecast(q, l, None, Some(KAPPA_FABLE), 200.0), forecast(&bare, l, None, Some(KAPPA_FABLE), 200.0));
    // past their first renewal these windows are out of the loads' reach and cost
    // nothing: held also at four times the same decision without them, timed here,
    // so a slower window path fails whatever the host's speed
    assert!(a.iter().zip(loads(16)).all(|(q, l)| q.five.is_none_or(|w| w.out_of_reach(l.total() + MOVER_RATE))));
    // the third fleet's windowed loads reach a full window, so every forecast
    // steps each renewal: the path the shortcut skips is timed there
    let heavy = binding(loads(16));
    assert!(a.iter().zip(&heavy).all(|(q, l)| q.five.is_none_or(|w| !w.out_of_reach(l.total()))));
    let fleets = [(a.clone(), loads(16)), (accounts(16), loads(16)), (a, heavy)];
    let [p, bare, binds] = alloc_p95s(&fleets)[..] else { unreachable!() };
    println!("sched alloc with five-hour windows P95 per decision {p:?} (none {bare:?}, binding {binds:?}), budgets {ALLOC_FIVE_BUDGET:?}, {ALLOC_FIVE_BINDS_BUDGET:?}");
    within("sched alloc five-hour", p, ALLOC_FIVE_BUDGET);
    within("sched alloc five-hour against none", p, bare * 4);
    within("sched alloc binding five-hour", binds, ALLOC_FIVE_BINDS_BUDGET);
    within("sched alloc binding five-hour against none", binds, bare.mul_f64(ALLOC_FIVE_BINDS_RATIO));
}

#[test]
fn sched_state_bytes() {
    let n = std::mem::size_of::<State>();
    println!("sched state {n} bytes, cap {STATE_CAP}");
    assert!(n <= STATE_CAP, "{n} bytes");
    assert!(n >= 64 * 16, "the pane slots are not all there: {n} bytes");
}

/// One full search of the pane plan at 64 panes × 16 accounts, some of
/// them running out inside the day.  Budget per search, on the core.
const PLAN_BUDGET: Duration = Duration::from_micros(529_906);

/// The standing plan re-timed and re-costed at the same size, on the
/// core.
const RETIME_BUDGET: Duration = Duration::from_micros(4_097);

/// One full search whose exhaustive pass enumerates the most joint
/// choices it allows.
const EXACT_BUDGET: Duration = Duration::from_micros(37_425);

fn plan_world(accounts: u8, panes: u64) -> (Vec<level2::Account>, Vec<level2::Pane>) {
    let a = (0..accounts)
        .map(|i| {
            let r = if i % 4 == 0 { 0.03 } else { 0.1 + 0.05 * f64::from(i % 7) };
            let q = Quant { id: i + 1, r, f: 0.3_f64.min(r) * f64::from(i % 2), t: 10.0 + 11.0 * f64::from(i), tf: 10.0 + 11.0 * f64::from(i), open: true, stale: false, window_unread: false, five: None };
            level2::Account { spare: q.n(), q, price: [0.9, 0.8 + 0.01 * f64::from(i % 5)], renewed: false }
        })
        .collect();
    let p = (0..panes)
        .map(|k| {
            let restricted = k % 5 == 0;
            let a = if restricted { 0.002 } else { 0.0 };
            let b = 0.001 + 0.0005 * (k % 7) as f64;
            level2::Pane {
                sid: 100 + k,
                on: (k % u64::from(accounts)) as u8 + 1,
                restricted,
                speed: [a, b],
                high: [a * 2.5, b * 1.5], low: [a * 0.3, b * 0.6], mean: [a, b],
                rewrite: 0.001,
                lost_work: 0.0,
                clean_per_h: 2.0,
                long_background: k % 9 == 0,
                earliest_h: 0.0,
                left: None,
                barred: Default::default(),
                switches_left: 6,
                disturb_left: 4,
                attended: false,
            }
        })
        .collect();
    (a, p)
}

fn plan_input<'a>(a: &'a [level2::Account], p: &'a [level2::Pane]) -> level2::Input<'a> {
    level2::Input { accounts: a, panes: p, young: [0.001, 0.003], window_full: KAPPA_FABLE, pi: 0.5, fleet_left: 8, notices_left: 4, stale_feed: false, limits: level2::Limits::STEADY }
}

/// The same under each profile, its own fleet and notice counts.
const PROFILES: [level2::Limits; 3] = [level2::Limits::STEADY, level2::Limits::BALANCED, level2::Limits::FULL];

fn profile_input<'a>(a: &'a [level2::Account], p: &'a [level2::Pane], lim: level2::Limits) -> level2::Input<'a> {
    level2::Input { fleet_left: lim.fleet_per_day, notices_left: lim.notices_per_hour, pi: lim.pi(0.5), limits: lim, ..plan_input(a, p) }
}

#[test]
fn sched_plan_perf_gate() {
    let (a, p) = plan_world(16, 64);
    let i = plan_input(&a, &p);
    let (mut times, mut walls) = (Vec::new(), Vec::new());
    let mut last = None;
    for _ in 0..40 {
        let (t0, w0) = (OnCore::now(), Instant::now());
        last = Some(black_box(level2::plan(black_box(&i), None)));
        times.push(t0.elapsed());
        walls.push(w0.elapsed());
    }
    let pl = last.expect("a plan");
    let full = p95(times.split_off(5));
    let wall = p95(walls.split_off(5));
    println!("sched plan P95 per full search {full:?} on the core, {wall:?} by the clock ({} switches, mode {}, {} active, {} simulations: {}; money {:.4} against {:.4} idle), budget {PLAN_BUDGET:?}", pl.switches.len(), pl.mode.word(), pl.active, pl.sims, pl.tally, pl.totals.money * 100.0, pl.idle.money * 100.0);
    let (a8, p12) = plan_world(8, 12);
    let i8 = plan_input(&a8, &p12);
    let mut small = Vec::new();
    for _ in 0..200 {
        let t0 = OnCore::now();
        black_box(level2::plan(black_box(&i8), None));
        small.push(t0.elapsed());
    }
    println!("sched plan P95 at today's size (8 accounts, 12 panes) {:?}", p95(small.split_off(10)));
    within("sched plan", full, PLAN_BUDGET);
}

#[test]
fn sched_plan_retime_perf_gate() {
    let (a, p) = plan_world(16, 64);
    let i = plan_input(&a, &p);
    let mut st = level2::standing::Standing::default();
    level2::pass::full(&mut st, &i, 1, 1_800_000_000);
    let (mut times, mut walls) = (Vec::new(), Vec::new());
    for k in 0..200 {
        let (t0, w0) = (OnCore::now(), Instant::now());
        let pass = black_box(level2::pass::retime(&mut st, black_box(&i), 1_800_000_000 + 2 * k));
        times.push(t0.elapsed());
        walls.push(w0.elapsed());
        // a pass that finds the structure gone returns at once and times
        // nothing
        let pass = pass.expect("the standing structure holds on the gate's input");
        assert!(!pass.plan.switches.is_empty(), "the re-time evaluated no switch");
    }
    let p = p95(times.split_off(10));
    println!("sched plan re-time P95 {p:?} on the core, {:?} by the clock, {} standing switches, budget {RETIME_BUDGET:?}", p95(walls.split_off(10)), st.switches.len());
    within("sched plan re-time", p, RETIME_BUDGET);
}

/// One full search at the same size in a release build, the shell's
/// build.  A full search runs at most once a minute (the triggers' rate
/// limit), so 30 ms is about 0.05% of one core; the design's 5 ms is
/// not held.
const PLAN_RELEASE_BUDGET: Duration = Duration::from_millis(30);

/// What the shell does on a 2-second tick with no full search due: the
/// triggers asked, the standing plan re-timed (its windows against the
/// clock), the routing table rebuilt from it and copied as publishing
/// it copies it, at the same size in a release build.  Three times the largest
/// P95 measured on mini2, kept well under a millisecond.
const TICK_RELEASE_BUDGET: Duration = Duration::from_micros(345);

/// A release budget is held only in a release build.
fn within_release(what: &str, p: Duration, budget: Duration) {
    if cfg!(debug_assertions) {
        println!("{what}: {p:?} against {budget:?} not held in a debug build");
        return;
    }
    within(what, p, budget);
}

#[test]
fn sched_plan_release_perf_gate() {
    let (a, p) = plan_world(16, 64);
    for lim in PROFILES {
        let i = profile_input(&a, &p, lim);
        let mut times = Vec::new();
        let mut last = None;
        for _ in 0..40 {
            let t0 = OnCore::now();
            last = Some(black_box(level2::plan(black_box(&i), None)));
            times.push(t0.elapsed());
        }
        let full = p95(times.split_off(5));
        let name = lim.profile.word();
        println!("sched plan release P95 per full search {full:?} ({name}), budget {PLAN_RELEASE_BUDGET:?}");
        // the objective's three runs on the plan found: a search works it
        // out once, on its result; costing every one of its simulations in
        // three scenarios would add two runs to each
        let pl = last.expect("a plan");
        let mut three = Vec::new();
        for _ in 0..40 {
            let t0 = OnCore::now();
            black_box(level2::objective::of_scheds(black_box(&i), &pl.scheds));
            three.push(t0.elapsed());
        }
        let three = p95(three.split_off(5));
        println!("sched plan release objective over three scenarios {three:?} ({name}): one more run per search {:?}; three scenarios at each of {} simulations would add {:?}", three / 3, pl.sims, three * 2 * pl.sims as u32 / 3);
        within_release(&format!("sched plan release {name}"), full, PLAN_RELEASE_BUDGET);
    }
}

#[test]
fn sched_plan_tick_perf_gate() {
    for lim in PROFILES {
        tick_gate(lim);
    }
}

fn tick_gate(lim: level2::Limits) {
    use level2::trigger::{Now, Triggers};
    let (a, p) = plan_world(16, 64);
    let i = profile_input(&a, &p, lim);
    let quants: Vec<Quant> = a.iter().map(|x| x.q.clone()).collect();
    let high: Vec<f64> = a.iter().map(|x| p.iter().filter(|q| q.on == x.q.id).map(|q| q.high[0] + q.high[1]).sum()).collect();
    let counted: Vec<u64> = p.iter().map(|q| q.sid).collect();
    let now = |at: i64| Now { at, accounts: &quants, high: &high, counted: &counted, offers: 0, refused: false, ended: false, outside: &[] };
    let (mut st, mut tr) = (level2::standing::Standing::default(), Triggers::default());
    let t0 = 1_800_000_000;
    assert!(tr.due(&now(t0)).is_some(), "the first pass searches");
    let r = level2::pass::full(&mut st, &i, 1, t0);
    tr.searched(&now(t0), &r.plan.empty.iter().map(|e| e[1]).collect::<Vec<_>>(), r.plan.cuts.get(1).copied().unwrap_or(1.0));
    let mut times = Vec::new();
    // ticks inside the triggers' minute: none asks for a full search
    for k in 1..=25 {
        let at = t0 + 2 * k;
        let t = OnCore::now();
        assert!(black_box(tr.due(&now(at))).is_none(), "a tick asked for a full search");
        let pass = black_box(level2::pass::retime(&mut st, black_box(&i), at)).expect("the standing structure holds");
        // the routing table every pass rebuilds, and the copy publishing it makes
        let table = black_box(level2::route::Routing::of(&i, &pass.plan));
        black_box(table.clone());
        times.push(t.elapsed());
        assert!(!pass.plan.switches.is_empty(), "the tick evaluated no switch");
    }
    let p = p95(times.split_off(3));
    println!("sched plan tick release P95 {p:?} ({}), {} standing switches, budget {TICK_RELEASE_BUDGET:?}", lim.profile.word(), st.switches.len());
    assert!(TICK_RELEASE_BUDGET < Duration::from_millis(1), "the tick's budget stays under a millisecond");
    within_release("sched plan tick", p, TICK_RELEASE_BUDGET);
}

/// Four accounts that last the day, five panes spread over them: each
/// pane may stay or go to any of the other three at once, 4^5 = 1024
/// joint choices, the exhaustive pass's cap.
fn exact_world() -> (Vec<level2::Account>, Vec<level2::Pane>) {
    let a = (0..4u8)
        .map(|i| {
            let t = 12.0 + 2.0 * f64::from(i);
            let q = Quant { id: i + 1, r: 0.9, f: 0.3, t: 30.0 + t, tf: t, open: true, stale: false, window_unread: false, five: None };
            level2::Account { spare: q.n(), q, price: [0.9, 0.8 + 0.01 * f64::from(i)], renewed: false }
        })
        .collect();
    let (_, mut p) = plan_world(4, 5);
    for (k, pane) in p.iter_mut().enumerate() {
        let b = 0.002 + 0.0005 * k as f64;
        (pane.restricted, pane.speed, pane.high, pane.long_background) = (false, [0.0, b], [0.0, b * 1.5], false);
    }
    (a, p)
}

#[test]
fn sched_plan_exact_worst_case_perf_gate() {
    let (a, p) = exact_world();
    let i = plan_input(&a, &p);
    let mut times = Vec::new();
    let mut last = None;
    for _ in 0..40 {
        let t0 = OnCore::now();
        last = Some(black_box(level2::plan(black_box(&i), None)));
        times.push(t0.elapsed());
    }
    let pl = last.expect("a plan");
    let p = p95(times.split_off(5));
    println!("sched plan P95 per full search in exact mode at its cap {p:?} ({} switches, mode {}, {} simulations), budget {EXACT_BUDGET:?}", pl.switches.len(), pl.mode.word(), pl.sims);
    assert_eq!(pl.mode, level2::Mode::Exact);
    assert!(pl.sims >= 1024, "{} simulations: the exhaustive pass did not reach its cap", pl.sims);
    within("sched plan exact", p, EXACT_BUDGET);
}

#[test]
fn sched_plan_state_bytes() {
    // the standing plan holds at most 128 switches and 64 pins
    let n = 128 * std::mem::size_of::<level2::standing::Planned>() + 64 * 16 + std::mem::size_of::<level2::standing::Standing>();
    println!("sched standing plan at most {n} bytes, cap {STATE_CAP}");
    assert!(n + std::mem::size_of::<State>() <= STATE_CAP);
}
