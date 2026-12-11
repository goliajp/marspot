//! Check B: the planner driving both weeks of a run against today's
//! rule driving both, both weeks counted, paired on forty seeds in each
//! world.
//!
//! A week's figures come from two runs on the same draws: one counted
//! from the start, one from the second week on; the first week is their
//! difference.  Counts are exact that way; a charged lapse is matched
//! against short demand of either week, so the split of J between the
//! weeks is the second week's own J and what both weeks add to it.
//!
//! Every switch at a rest is tagged with its reason when it is taken
//! (`loop_rest::onto_lapse`): lapse when, as the accounts read, its
//! target would leave week to lapse at its next renewal without it.  The
//! switches tagged lapse in one step are one group, and a group is
//! lapse-use only when a fork shows it: the run is forked before that
//! step, the fork holds every pane of the group off its switch until
//! that switch's target next renews, and the group's targets lapse more
//! there, summed, than in the run that took it.  Forking a switch alone
//! lets another pane of its step take its place, so switches that stand
//! in for each other would all read as averting nothing.  A fork runs to
//! the last of those renewals only, at most a week; the run is stepped
//! past its end for the renewals that fall after it.  Ordinary switches
//! are the rest.
//!
//! The pass rule, per world: J with every lapsed point at one over both
//! weeks no worse than today's by more than two standard errors of the
//! paired difference; in each week refusals no more than today's plus
//! two standard errors; in each week the switches the fleet's limit
//! counts no more than its cap a day in any seed-week, and ordinary
//! switches no more than today's rule's on the same seeds (lapse-use
//! switches are printed and exempt).  It is asserted in every world.

use super::Limits;
use super::loop_kinds::World;
use super::loop_price::Pricing;
use super::loop_run::{Loop, Moved};
use super::loop_fork::{self, Hold, renew_of};
use super::loop_world::{Policy, WEEK, Week, Weeks, run_weeks};

const TODAY: Policy = Policy::Today { bias: 1.0 };
const PLANNER: Policy = Policy::Planner { bias: 1.0, short: 1.0, shell: false };
const PARTS: [&str; 9] = ["J", "J bare", "lapse pts", "refusals", "switches", "counted", "tagged lapse", "lapse-use", "ordinary"];
/// Less lapsed than this at the target's renewal, weeks, is no lapse
/// averted.
const AVERTS: f64 = 1e-6;

fn parts(w: &Week) -> [f64; 9] {
    [100.0 * w.total, 100.0 * w.total_bare, 100.0 * w.lapse_w, w.refusals as f64, w.switches as f64, w.counted as f64, 0.0, 0.0, 0.0]
}

/// The run of `policy` with both weeks counted, and each switch it took
/// with whether a fork of its group shows it used week that would have
/// lapsed.
fn forked(seed: u64, policy: Policy, world: World) -> (Week, Vec<(Moved, bool)>) {
    let mut l = Loop::new(seed, Weeks { drive: [policy; 2], from: 0 }, Limits::STEADY, Pricing::Fixed, world);
    // per group of tagged switches: their indices, and per target with
    // its next renewal what lapsed there in the fork that held the group
    let mut groups: Vec<(Vec<usize>, Vec<(u8, i64, f64)>)> = Vec::new();
    while !l.done() {
        let snap = l.clone();
        let n = l.moved.len();
        l.step();
        let group: Vec<usize> = (n..l.moved.len()).filter(|&i| l.moved[i].lapse).collect();
        if group.is_empty() {
            continue;
        }
        let holds: Vec<Hold> = group.iter().map(|&i| l.moved[i]).map(|m| Hold { k: Some(m.k), from: m.from, to: m.to, renew: renew_of(&l, m.to) }).collect();
        let (f, _) = loop_fork::held(&snap, &holds);
        let mut targets: Vec<(u8, i64)> = holds.iter().map(|h| (h.to, h.renew)).collect();
        targets.sort_unstable();
        targets.dedup();
        groups.push((group, targets.into_iter().map(|(to, renew)| (to, renew, lapsed(&f, to, renew))).collect()));
    }
    let week = l.week();
    let end = groups.iter().flat_map(|g| g.1.iter().map(|t| t.1)).max().unwrap_or(0);
    while l.now <= end {
        l.step();
    }
    let mut out: Vec<(Moved, bool)> = l.moved.iter().take_while(|m| m.at < 2 * WEEK).map(|m| (*m, false)).collect();
    for (group, targets) in groups {
        let averted: f64 = targets.iter().map(|&(to, renew, h)| h - lapsed(&l, to, renew)).sum();
        for i in group {
            out[i].1 = averted > AVERTS;
        }
    }
    (week, out)
}

/// The week that lapsed on account `id` at its renewal at `at`.
fn lapsed(l: &Loop, id: u8, at: i64) -> f64 {
    l.renewed.iter().find(|r| r.0 == at && r.1 == id).expect("the renewal ran").2
}

/// Mean and standard error of the mean.
fn mean_se(d: &[f64]) -> (f64, f64) {
    let n = d.len() as f64;
    let m = d.iter().sum::<f64>() / n;
    (m, (d.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / (n - 1.0) / n).sqrt())
}

/// One seed and policy: `[week 1, week 2, both]`.
fn seed_policy(k: u64, p: Policy, world: World) -> [[f64; 9]; 3] {
    let (both, moved) = forked(k, p, world);
    let both = parts(&both);
    let second = parts(&run_weeks(k, Weeks { drive: [p; 2], from: WEEK }, world));
    let mut out = [std::array::from_fn(|i| both[i] - second[i]), second, both];
    for (m, used) in &moved {
        for wk in [usize::from(m.at >= WEEK), 2] {
            out[wk][6] += f64::from(u8::from(m.lapse));
            out[wk][7] += f64::from(u8::from(*used));
            out[wk][8] += f64::from(u8::from(!*used));
        }
    }
    for (wk, o) in out.iter().enumerate() {
        assert_eq!(o[7] + o[8], o[4], "seed {k} {p:?} week {wk}: the switches logged are not the switches counted");
    }
    out
}

/// Per seed, `[week 1, week 2, both]` of today's rule and the planner.
fn runs(world: World, seeds: &[u64]) -> Vec<[[[f64; 9]; 3]; 2]> {
    std::thread::scope(|s| {
        let h: Vec<_> = seeds.iter().map(|&k| s.spawn(move || [TODAY, PLANNER].map(|p| seed_policy(k, p, world)))).collect();
        h.into_iter().map(|h| h.join().expect("a run ran")).collect()
    })
}

/// The world's table and whether it passes.
fn check(world: World, seeds: &[u64]) -> bool {
    let rows = runs(world, seeds);
    for (k, r) in seeds.iter().zip(&rows) {
        let f = |x: &[[f64; 9]; 3]| x.iter().flatten().map(|v| format!("{v:.3}")).collect::<Vec<_>>().join(",");
        println!("CHECKB-SEED,{},{k},today,{}", world.name, f(&r[0]));
        println!("CHECKB-SEED,{},{k},planner,{}", world.name, f(&r[1]));
    }
    let cap = 7.0 * Limits::STEADY.fleet_per_day as f64;
    let mut pass = true;
    for (wk, name) in ["week 1", "week 2", "both"].iter().enumerate() {
        let mut line = format!("CHECKB {} {name}:", world.name);
        for (i, part) in PARTS.iter().enumerate() {
            let t: Vec<f64> = rows.iter().map(|r| r[0][wk][i]).collect();
            let p: Vec<f64> = rows.iter().map(|r| r[1][wk][i]).collect();
            let d: Vec<f64> = t.iter().zip(&p).map(|(t, p)| p - t).collect();
            let (dm, se) = mean_se(&d);
            line += &format!(" {part} today {:.3} planner {:.3} diff {dm:+.3} (se {se:.3});", mean_se(&t).0, mean_se(&p).0);
            let bar = match (wk, *part) {
                (2, "J") => Some(dm <= 2.0 * se),
                (0 | 1, "refusals") => Some(dm <= 2.0 * se),
                (0 | 1, "ordinary") => Some(dm <= 0.0),
                (0 | 1, "counted") => Some(p.iter().all(|x| *x <= cap)),
                _ => None,
            };
            if let Some(ok) = bar {
                line += if ok { " [bar holds]" } else { " [bar FAILS]" };
                pass &= ok;
            }
        }
        let most = rows.iter().map(|r| r[1][wk][5]).fold(0.0, f64::max);
        println!("{line} most counted in a seed-week {most:.0} (cap {cap:.0} a week)");
    }
    println!("CHECKB {}: {}", world.name, if pass { "PASS" } else { "FAIL" });
    pass
}

#[test]
#[ignore = "160 two-week runs per world and a fork for every step with a switch tagged lapse; run with --release -- --ignored"]
fn sched_level2_closed_loop_check_b() {
    let seeds: Vec<u64> = (1000..1020).chain(7000..7020).collect();
    let mut all = true;
    for world in [World::OLD, World::BASE, World::PURE, World::SLACK] {
        all &= check(world, &seeds);
    }
    assert!(all, "check B fails: see the CHECKB lines");
}

/// Today's rule from seed 1000 up to its first switch at a rest: the
/// state before that step, the switch, and how many were logged before.
fn first_switch() -> (Loop, Moved, usize) {
    let mut l = Loop::new(1000, Weeks { drive: [TODAY; 2], from: 0 }, Limits::STEADY, Pricing::Fixed, World::OLD);
    loop {
        assert!(!l.done(), "no switch at a rest in the run");
        let (snap, n) = (l.clone(), l.moved.len());
        l.step();
        if let Some(m) = l.moved.get(n) {
            return (snap, *m, n);
        }
    }
}

#[test]
fn a_held_fork_holds_only_the_switch_it_tests() {
    let (snap, m, n) = first_switch();
    let other = if m.to == 1 { 2 } else { 1 };
    let mut elsewhere = snap.clone();
    elsewhere.panes[m.k].held = (2 * WEEK, m.from, other);
    elsewhere.step();
    assert!(elsewhere.moved[n..].iter().any(|x| x.k == m.k && x.to == m.to), "a hold onto another account kept the pane from {}", m.to);
    let mut same = snap;
    same.panes[m.k].held = (2 * WEEK, m.from, m.to);
    same.step();
    assert!(!same.moved[n..].iter().any(|x| x.k == m.k), "the held switch went ahead");
}

#[test]
fn stepping_past_the_end_counts_nothing_more() {
    let mut l = Loop::new(1000, Weeks { drive: [TODAY; 2], from: 0 }, Limits::STEADY, Pricing::Fixed, World::OLD);
    let end = l.finish();
    let renewed = l.renewed.len();
    while l.now < 2 * WEEK + 86_400 {
        l.step();
    }
    assert!(l.renewed.len() > renewed, "no account renewed in the day past the end");
    assert_eq!(l.week(), end);
}

#[test]
fn a_group_fork_holds_every_switch_of_its_step() {
    let mut l = Loop::new(1000, Weeks { drive: [PLANNER; 2], from: 0 }, Limits::STEADY, Pricing::Fixed, World::BASE);
    let (snap, n) = loop {
        assert!(!l.done(), "no step with two switches at a rest in the run");
        let (snap, n) = (l.clone(), l.moved.len());
        l.step();
        if l.moved.len() >= n + 2 {
            break (snap, n);
        }
    };
    let holds: Vec<Hold> = l.moved[n..].iter().map(|m| Hold { k: Some(m.k), from: m.from, to: m.to, renew: snap.now + STEP_AHEAD }).collect();
    let (forked, _) = loop_fork::held(&snap, &holds);
    for h in &holds {
        let k = h.k.expect("a pane");
        assert!(!forked.moved[n..].iter().any(|x| x.k == k && x.to == h.to && x.at <= h.renew), "pane {k} went onto {} while held", h.to);
    }
}

/// A hold this long past the step it starts at.
const STEP_AHEAD: i64 = 3600;
