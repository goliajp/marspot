use super::*;

/// World, policy, seed, days, and the digest recorded: the same on
/// every machine.  It changes with the policies and is then recorded
/// again; a machine that reads another has a decision resting on its
/// platform.
const RECORDED: [(&str, Kind, u64, i64, u64); 2] = [("short", Kind::Today, 7, 7, 0x6811_50d6_2658_a267), ("short", Kind::Planner, 7, 1, 0xd6de_29a6_c9be_6bdd)];

fn short_script(hours: i64) -> Script {
    let mut s = synth::generate(&synth::SHORT, 3, (hours as usize).div_ceil(168));
    s.end = hours * 3600;
    s
}

fn short_run(world: &str, policy: Kind, seed: u64, hours: i64, dense: bool) -> Outcome {
    let w = [synth::SHORT, synth::OLD].into_iter().find(|w| w.name == world).expect("a world");
    let mut s = synth::generate(&w, seed, (hours as usize).div_ceil(168));
    s.end = hours * 3600;
    let mut c = Config::new(&s, policy, w.name, seed);
    c.warmup = 0;
    c.dense = dense;
    run(&c)
}

/// The same run passed every two seconds and passed only at events and
/// at the moments `due` names: every line and every term the same.
fn dense_agrees(policy: Kind, hours: i64) {
    let t0 = std::time::Instant::now();
    let sparse = short_run("short", policy, 3, hours, false);
    let t1 = std::time::Instant::now();
    let dense = short_run("short", policy, 3, hours, true);
    let count = |tag: &str| sparse.log.iter().filter(|l| l.1 == tag).count();
    let (moves, notices, refused) = (count("sim.switch"), count("sim.notice"), count("sim.refused"));
    println!("{}: sparse {} passes in {:?}, dense {} passes in {:?}, {} lines ({moves} moves, {notices} notices, {refused} refusals), digest {:016x}", policy.name(), sparse.passes, t1 - t0, dense.passes, t1.elapsed(), sparse.log.len(), sparse.digest);
    assert!(moves > 0 && refused > 0, "the run moved a pane and refused one");
    let renewed = short_script(hours).windowed.iter().filter(|a| a.renew[0] < hours * 3600).count();
    assert!(renewed >= 2, "accounts renewed during the run");
    {
        assert!(dense.passes > 10 * sparse.passes, "the dense driver passed every two seconds");
        let first = sparse.log.iter().zip(&dense.log).position(|(a, b)| a != b);
        assert_eq!(first.map(|k| (&sparse.log[k], &dense.log[k])), None, "{}: the first line that differs", policy.name());
        assert_eq!(sparse.log.len(), dense.log.len(), "{}", policy.name());
        assert_eq!(sparse.weeks, dense.weeks, "{}: every term", policy.name());
        assert_eq!(sparse.digest, dense.digest);
    }
}

#[test]
fn sched_sim_today_passed_every_two_seconds_and_at_events_and_due_agree() {
    dense_agrees(Kind::Today, 7 * 24);
}

#[test]
fn sched_sim_planner_passed_every_two_seconds_and_at_events_and_due_agree() {
    // the planner's passes every two seconds are dear in a debug build
    dense_agrees(Kind::Planner, 3 * 24);
}

/// A pass whose actions moved a pane asks for a pass the second after:
/// the planner planned it on the panes before the move, and a standing
/// switch of a pane moved off the account that refused it no longer
/// holds at the next scan.  A later pass is not held to it.
#[test]
fn sched_sim_planner_passes_again_after_its_own_moves() {
    let s = short_script(24);
    let st = state::State::new(&s);
    let mut d = policy::Driver::new(Kind::Planner, Limits::STEADY, &s, false);
    let t = 5000;
    let (before, later) = (d.due(&st, t), d.due(&st, t + 2));
    assert!(before.is_none_or(|b| b > t + 1), "{before:?}");
    d.moved(&st, t);
    assert_eq!(d.due(&st, t), Some(t + 1));
    assert_eq!(d.due(&st, t + 2), later);
}

#[test]
fn sched_sim_digest_is_the_same_on_every_machine() {
    let mut read = Vec::new();
    for (world, policy, seed, days, want) in RECORDED {
        let a = short_run(world, policy, seed, 24 * days, false);
        let b = short_run(world, policy, seed, 24 * days, false);
        assert_eq!(a.digest, b.digest, "the same run twice");
        println!("sim digest {world} {} seed {seed}: {:016x} (refusals {}, switches {}, total {:.3} points)", policy.name(), a.digest, a.sum.refusals, a.sum.switches, 100.0 * a.sum.total);
        read.push((a.digest, want));
    }
    assert!(read.iter().all(|(a, w)| a == w), "{read:x?}");
}

/// The planner's switches on a day of the short world that avert a
/// refusal are made as the shell makes an exempt order: logged
/// `plan_exempt` and left out of the fleet's day (`clock::counts_today`).
#[test]
fn sched_sim_a_planned_switch_that_averts_a_refusal_is_left_out_of_the_day() {
    use crate::sched::drive::clock;
    let o = short_run("short", Kind::Planner, 7, 24, false);
    let whys: Vec<&str> = o.log.iter().filter(|l| l.1 == "sim.switch").filter_map(|l| l.2.split(' ').find_map(|w| w.strip_prefix("why="))).collect();
    println!("the planner's switches on seed 7: {whys:?}");
    assert!(whys.contains(&clock::EXEMPT_ORDER), "{whys:?}");
    assert!(!clock::counts_today(clock::EXEMPT_ORDER));
}

/// The planner that prices the turn in flight against the same planner
/// pricing it at nothing (`input::UNPRICED_CUT`, the planner before),
/// on the same tree: a day of the short world, where no pane has live
/// background work, so a notice-switch still cuts the turn in flight and
/// the simulator charges that turn's use.  Seeds 1 to 40, paired per
/// seed; the priced planner may not pay more per seed than twice the
/// difference's standard error, at the run's own prices and at the
/// measured costs alike.  A single seed can take a switch more (on most
/// seeds the two plans are the same run), so the pairs are what the
/// price is judged by.  The bar this replaces was a limit on five seeds'
/// sums pinned to one reading, which failed on any change of the
/// planner's behaviour whether or not the price still helped.
#[test]
fn sched_sim_planner_pricing_the_turn_in_flight_pays_less_over_seeds() {
    use crate::sched::drive::input::UNPRICED_CUT;
    // each run on a fresh thread of its own, so the switch set in one
    // reaches no other
    let runs = crate::sched::level2::fan::map((1..=40).flat_map(|seed| [(seed, false), (seed, true)]), |(seed, unpriced)| {
        UNPRICED_CUT.set(unpriced);
        let o = short_run("short", Kind::Planner, seed, 24, false);
        [100.0 * o.sum.total, 100.0 * o.sum.total_measured()]
    });
    let mut d: [Vec<f64>; 2] = Default::default();
    for (seed, pair) in (1..).zip(runs.chunks(2)) {
        let (p, u) = (pair[0], pair[1]);
        println!("seed {seed}: priced total {:.3} measured {:.3}, unpriced total {:.3} measured {:.3} points", p[0], p[1], u[0], u[1]);
        for ((dk, p), u) in d.iter_mut().zip(p).zip(u) {
            dk.push(p - u);
        }
    }
    for (what, xs) in ["total", "measured"].into_iter().zip(&d) {
        let n = xs.len() as f64;
        let mean = xs.iter().sum::<f64>() / n;
        let se = (xs.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.0) / n).sqrt();
        println!("{what}: priced minus unpriced per seed {mean:+.3} points, se {se:.3}");
        assert!(mean <= 2.0 * se + 1e-9, "{what}: the priced planner paid {mean:+.3} points a seed more than the unpriced one, over twice its standard error {se:.3}");
    }
}

#[test]
fn sched_sim_streams_are_keyed_by_world_seed_and_name() {
    let mut a = crate::sched::sim::r#gen::rng::Stream::new("base", 1, "demand");
    let mut b = crate::sched::sim::r#gen::rng::Stream::new("base", 1, "demand");
    let mut c = crate::sched::sim::r#gen::rng::Stream::new("base", 1, "desk");
    let mut d = crate::sched::sim::r#gen::rng::Stream::new("base", 2, "demand");
    let (x, y, z, w) = (a.uniform(), b.uniform(), c.uniform(), d.uniform());
    assert_eq!(x, y);
    assert!(x != z && x != w);
}

#[test]
fn sched_sim_a_lapse_is_charged_no_more_than_lapsed_or_short_over_weeks() {
    let o = short_run("short", Kind::Today, 5, 21 * 24, false);
    let lapsed: f64 = o.weeks.iter().map(|w| w.lapse_w).sum();
    let charged: f64 = o.weeks.iter().map(|w| w.lapse_w_charged).sum();
    let short: f64 = o.weeks.iter().map(|w| w.unmet).sum();
    assert!(charged <= lapsed + 1e-9 && charged <= short + 1e-9, "charged {charged} lapsed {lapsed} short {short}");
    assert_eq!(o.weeks.len(), 3);
}

const TRACE: &str = "\
3600\tacct\tagent=windowed acct=P1 week_renews=90000 fable_renews=90000
3610\tread\tagent=windowed sid=0 acct=P1 week=0.5 fable=0.2 week_renews=90000 fable_renews=90000 open=1 measured_at=3600
3610\tread\tagent=windowed sid=0 acct=P2 week=1 fable=1 week_renews=200000 fable_renews=200000 open=1 measured_at=3600
3620\tpane\tagent=windowed sid=7 acct=P1 class=fable
3900\tuse\tagent=windowed sid=7 acct=P1 class=fable pts=0.5
3900\tuse\tagent=windowed sid=7 acct=P1 class=other pts=0.25
4000\tturn\tagent=windowed sid=7 acct=P1 state=rest
4200\tuse\tagent=windowed sid=7 acct=P1 class=other pts=1
4300\tboundary\tagent=windowed sid=7 acct=P1 tasks=0 oldest_s=- helpers=0 child=1 timer=0 user=1 focus=0 tokens=50000
4800\tuse\tagent=windowed sid=7 acct=P1 class=other pts=1
5000\tswitch_cost\tagent=windowed sid=7 acct=P2 ctx=1000 rw=900 rw1h=900 regen=1 hit=1/10
9000\tpane\tagent=windowed sid=7 class=fable end=1
9000\tuse\tagent=credited sid=9 acct=P1 model=- in=10 cached=0 out=1
";

#[test]
fn sched_sim_trace_reads_accounts_panes_turns_and_samples() {
    let s = trace::read(TRACE).expect("a script");
    assert_eq!(s.windowed.len(), 2);
    assert_eq!((s.windowed[0].w, s.windowed[0].v), (0.5, 0.4));
    assert_eq!(s.windowed[0].renew, vec![90000 - 3600]);
    assert_eq!(s.panes.len(), 1, "the Credited pane is left out");
    let p = &s.panes[0];
    assert!(p.fable_main && p.on == 1 && p.born == 20 && p.end == 9000 - 3600 && p.ctx == 50000);
    let t: Vec<(i64, i64, bool, bool)> = p.turns.iter().map(|t| (t.at, t.until, t.attended, t.rest)).collect();
    assert_eq!(t, vec![(300, 400, false, false), (400, 600, false, true), (600, 900, false, false), (1200, 1500, true, false)]);
    assert_eq!(p.turns[0].rate, [0.5 / 100.0 * 12.0, 0.25 / 100.0 * 12.0]);
    assert_eq!(s.samples.len(), 1);
}
