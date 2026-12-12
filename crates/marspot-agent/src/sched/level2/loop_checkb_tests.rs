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
//! target would leave week to lapse at its next renewal without it.  A
//! switch tagged lapse is lapse-use only when a fork shows it: the run is
//! forked before the step of the first switch of its group, the fork
//! holds every switch of the group off its move until the move's target
//! renews (a move a refusal forces may still land there), and the
//! switch's target lapses more at that renewal than in the run.  Ordinary
//! switches are the rest.  A fork runs to the last renewal it reads, at
//! most a week past its start; the run is stepped past its end for the
//! renewals that fall after it.
//!
//! Three groupings are read side by side, each a column pair of the
//! table:
//! - `one`: each switch alone.  Another pane can take its place in the
//!   fork, so switches that stand in for one another read ordinary.
//! - `pass`: every switch taken from one planning pass's output.  Today's
//!   rule plans nothing and decides one switch at a time, so its switches
//!   are each a group of one.  It reads nearly the same as `one`.
//! - `target`: every tagged switch onto one account until its next
//!   renewal, the fork holding every pane off that account.  This is the
//!   gate's reading: switches that stand in for one another come from
//!   different planning passes, and only this grouping puts them in one
//!   group.
//!
//! The pass rule, per world: J with every lapsed point at one over both
//! weeks no worse than today's by more than two standard errors of the
//! paired difference; in each week refusals no more than today's plus
//! two standard errors; in each week the switches the fleet's limit
//! counts no more than its cap a day in any seed-week, and ordinary
//! switches by the `target` reading no more than today's rule's on the
//! same seeds (lapse-use switches are printed and exempt).  It is
//! asserted in every world; the other readings' ordinary bars are
//! printed only.

use super::Limits;
use super::loop_fork::{self, Hold, renew_of};
use super::loop_kinds::World;
use super::loop_streams::fan;
use super::loop_price::Pricing;
use super::loop_run::{Loop, Moved};
use super::loop_world::{Policy, STEP, WEEK, Week, Weeks, run_weeks};

const TODAY: Policy = Policy::Today { bias: 1.0 };
const PLANNER: Policy = Policy::Planner { bias: 1.0, short: 1.0, shell: false };
/// The groupings, in the order of a switch's verdicts.
const READS: [&str; 3] = ["one", "pass", "target"];
/// The reading the bar is asserted on.
const GATE: usize = 2;
const N: usize = 7 + 2 * READS.len();
const PARTS: [&str; N] = [
    "J",
    "J bare",
    "lapse pts",
    "refusals",
    "switches",
    "counted",
    "tagged lapse",
    "lapse-use one",
    "ordinary one",
    "lapse-use pass",
    "ordinary pass",
    "lapse-use target",
    "ordinary target",
];
/// Less lapsed than this at the target's renewal, weeks, is no lapse
/// averted.
const AVERTS: f64 = 1e-6;

fn parts(w: &Week) -> [f64; N] {
    let mut p = [0.0; N];
    p[..6].copy_from_slice(&[100.0 * w.total, 100.0 * w.total_bare, 100.0 * w.lapse_w, w.refusals as f64, w.switches as f64, w.counted as f64]);
    p
}

/// The switches tagged lapse onto `to` until its renewal at `renew`,
/// from `first` on, and what lapsed there in the fork that held them.
struct Group {
    to: u8,
    renew: i64,
    first: i64,
    lapse: f64,
    members: Vec<usize>,
}

/// The switches of one planning pass's output, the run as it stood
/// before the step of the first, and each member's target renewal.
struct Batch {
    pass: u64,
    snap: Loop,
    members: Vec<(usize, i64)>,
}

/// One run with its groups: the run stepped past every renewal a fork
/// reads, its counted weeks, the target groups, the pass batches, and
/// per switch tagged lapse what lapsed at its target's renewal in the
/// fork of it alone.
struct Run {
    l: Loop,
    week: Week,
    groups: Vec<Group>,
    batches: Vec<Batch>,
    alone: Vec<Option<(i64, f64)>>,
}

/// The run of `policy` with both weeks counted, forked by every reading.
fn grouped(seed: u64, policy: Policy, world: World) -> Run {
    let mut l = Loop::new(seed, Weeks { drive: [policy; 2], from: 0 }, Limits::STEADY, Pricing::Fixed, world);
    let mut groups: Vec<Group> = Vec::new();
    let mut batches: Vec<Batch> = Vec::new();
    let mut alone: Vec<Option<(i64, f64)>> = Vec::new();
    while !l.done() {
        let snap = l.clone();
        let n = l.moved.len();
        l.step();
        for i in n..l.moved.len() {
            let m = l.moved[i];
            let renew = renew_of(&l, m.to);
            alone.push(None);
            if let Some(pass) = m.pass {
                match batches.iter_mut().find(|b| b.pass == pass) {
                    Some(b) => b.members.push((i, renew)),
                    None => batches.push(Batch { pass, snap: snap.clone(), members: vec![(i, renew)] }),
                }
            }
            if !m.lapse {
                continue;
            }
            let (f, _) = loop_fork::held(&snap, &[Hold { k: Some(m.k), from: m.from, to: m.to, renew }]);
            alone[i] = Some((renew, lapsed(&f, m.to, renew)));
            if let Some(g) = groups.iter_mut().find(|g| g.to == m.to && g.renew == renew) {
                g.members.push(i);
                continue;
            }
            let (f, _) = loop_fork::held(&snap, &[Hold { k: None, from: 0, to: m.to, renew }]);
            groups.push(Group { to: m.to, renew, first: m.at, lapse: lapsed(&f, m.to, renew), members: vec![i] });
        }
    }
    batches.retain(|b| b.members.iter().any(|&(i, _)| l.moved[i].lapse));
    let week = l.week();
    let end = groups.iter().map(|g| g.renew).chain(batches.iter().flat_map(|b| b.members.iter().map(|x| x.1))).max().unwrap_or(0);
    while l.now <= end {
        l.step();
    }
    Run { l, week, groups, batches, alone }
}

/// The fork of a batch: each member pane's first move in it held until
/// its target renews, stepped past every member's renewal.
fn batch_fork(b: &Batch, l: &Loop) -> Loop {
    let mut holds: Vec<Hold> = Vec::new();
    for &(i, renew) in &b.members {
        let m = l.moved[i];
        if !holds.iter().any(|h| h.k == Some(m.k)) {
            holds.push(Hold { k: Some(m.k), from: m.from, to: m.to, renew });
        }
    }
    let (mut f, _) = loop_fork::held(&b.snap, &holds);
    let end = b.members.iter().map(|x| x.1).max().expect("a batch has members");
    while f.now <= end {
        f.step();
    }
    f
}

/// The run of `policy` with both weeks counted, and each switch it took
/// with, per reading in `READS` order, whether the fork of its group
/// shows it used week that would have lapsed.
fn forked(seed: u64, policy: Policy, world: World) -> (Week, Vec<(Moved, [bool; 3])>) {
    let r = grouped(seed, policy, world);
    (r.week, verdicts(&r))
}

/// Each switch of `r` before the end with its verdicts.
fn verdicts(r: &Run) -> Vec<(Moved, [bool; 3])> {
    let l = &r.l;
    let averts = |f: &Loop, i: usize, renew: i64| lapsed(f, l.moved[i].to, renew) - lapsed(l, l.moved[i].to, renew) > AVERTS;
    let mut out: Vec<(Moved, [bool; 3])> = l.moved.iter().take_while(|m| m.at < 2 * WEEK).map(|m| (*m, [false; 3])).collect();
    for (i, a) in r.alone.iter().enumerate() {
        if let Some((renew, lapse)) = a {
            let used = lapse - lapsed(l, l.moved[i].to, *renew) > AVERTS;
            // today's rule plans nothing: each switch is its own pass
            out[i].1 = [used, used && l.moved[i].pass.is_none(), false];
        }
    }
    for b in &r.batches {
        let f = batch_fork(b, l);
        for &(i, renew) in b.members.iter().filter(|&&(i, _)| l.moved[i].lapse) {
            out[i].1[1] = averts(&f, i, renew);
        }
    }
    for g in &r.groups {
        let used = g.lapse - lapsed(l, g.to, g.renew) > AVERTS;
        for &i in &g.members {
            out[i].1[2] = used;
        }
    }
    out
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
fn seed_policy(k: u64, p: Policy, world: World) -> [[f64; N]; 3] {
    let (both, moved) = forked(k, p, world);
    let both = parts(&both);
    let second = parts(&run_weeks(k, Weeks { drive: [p; 2], from: WEEK }, world));
    let mut out = [std::array::from_fn(|i| both[i] - second[i]), second, both];
    for (m, used) in &moved {
        for wk in [usize::from(m.at >= WEEK), 2] {
            out[wk][6] += f64::from(u8::from(m.lapse));
            for (r, u) in used.iter().enumerate() {
                out[wk][7 + 2 * r] += f64::from(u8::from(*u));
                out[wk][8 + 2 * r] += f64::from(u8::from(!*u));
            }
        }
    }
    for (wk, o) in out.iter().enumerate() {
        for r in 0..READS.len() {
            assert_eq!(o[7 + 2 * r] + o[8 + 2 * r], o[4], "seed {k} {p:?} week {wk} {}: the switches logged are not the switches counted", READS[r]);
        }
    }
    out
}

/// Per seed, `[week 1, week 2, both]` of today's rule and the planner.
fn runs(world: World, seeds: &[u64]) -> Vec<[[[f64; N]; 3]; 2]> {
    fan::map(seeds, |&k| [TODAY, PLANNER].map(|p| seed_policy(k, p, world)))
}

/// The world's table and whether it passes.
fn check(world: World, seeds: &[u64]) -> bool {
    let rows = runs(world, seeds);
    for (k, r) in seeds.iter().zip(&rows) {
        let f = |x: &[[f64; N]; 3]| x.iter().flatten().map(|v| format!("{v:.3}")).collect::<Vec<_>>().join(",");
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
            let ordinary = (0..READS.len()).find(|&r| i == 8 + 2 * r);
            let bar = match (wk, *part) {
                (2, "J") => Some(dm <= 2.0 * se),
                (0 | 1, "refusals") => Some(dm <= 2.0 * se),
                (0 | 1, _) if ordinary.is_some() => Some(dm <= 0.0),
                (0 | 1, "counted") => Some(p.iter().all(|x| *x <= cap)),
                _ => None,
            };
            if let Some(ok) = bar {
                let gated = ordinary.is_none_or(|r| r == GATE);
                line += match (ok, gated) {
                    (true, true) => " [bar holds]",
                    (false, true) => " [bar FAILS]",
                    (true, false) => " [read only: holds]",
                    (false, false) => " [read only: fails]",
                };
                pass &= ok || !gated;
            }
        }
        let most = rows.iter().map(|r| r[1][wk][5]).fold(0.0, f64::max);
        println!("{line} most counted in a seed-week {most:.0} (cap {cap:.0} a week)");
    }
    println!("CHECKB {}: {}", world.name, if pass { "PASS" } else { "FAIL" });
    pass
}

#[test]
#[ignore = "160 two-week runs per world, forked for each switch tagged lapse and for each of its groups; run with --release -- --ignored"]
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
fn a_group_is_every_tagged_switch_onto_its_target_until_it_renews() {
    let Run { l, groups, .. } = grouped(1000, PLANNER, World::BASE);
    let tagged: Vec<usize> = (0..l.moved.len()).filter(|&i| l.moved[i].lapse && l.moved[i].at < 2 * WEEK).collect();
    let mut seen: Vec<usize> = groups.iter().flat_map(|g| g.members.iter().copied()).collect();
    seen.sort_unstable();
    assert_eq!(seen, tagged, "the groups do not hold each tagged switch once");
    for g in &groups {
        assert_eq!(l.moved[g.members[0]].at, g.first);
        for &i in &g.members {
            let m = l.moved[i];
            assert!(m.to == g.to && m.at >= g.first && m.at < g.renew, "switch {i} onto {} at {} is outside the group onto {} until {}", m.to, m.at, g.to, g.renew);
        }
        assert!(!groups.iter().any(|h| !std::ptr::eq(g, h) && h.to == g.to && h.renew == g.renew), "two groups onto {} until {}", g.to, g.renew);
    }
    assert!(groups.iter().any(|g| g.members.iter().any(|&i| l.moved[i].at > g.first)), "no group spans two steps in the run");
}

#[test]
fn a_batch_is_every_switch_of_one_pass() {
    let Run { l, batches, .. } = grouped(1000, PLANNER, World::BASE);
    let before: Vec<usize> = (0..l.moved.len()).filter(|&i| l.moved[i].at < 2 * WEEK).collect();
    let pass = |i: usize| l.moved[i].pass.expect("a planner switch carries its pass");
    for b in &batches {
        assert!(b.members.iter().any(|&(i, _)| l.moved[i].lapse), "a batch without a tagged switch was forked");
        assert!(b.snap.now <= l.moved[b.members[0].0].at, "the batch's fork starts after its first switch");
        for &(i, renew) in &b.members {
            assert_eq!(pass(i), b.pass, "switch {i} is in another pass's batch");
            assert!(renew > l.moved[i].at, "switch {i}'s renewal is not after it");
        }
        let f = batch_fork(b, &l);
        let n0 = b.snap.moved.len();
        for (j, &(i, renew)) in b.members.iter().enumerate() {
            let m = l.moved[i];
            if b.members[..j].iter().any(|&(e, _)| l.moved[e].k == m.k) {
                continue;
            }
            assert_eq!(f.panes[m.k].held, (renew + STEP, m.from, m.to), "the pass fork does not hold switch {i}");
            let early = f.moved[n0..].iter().find(|x| x.k == m.k && x.from == m.from && x.to == m.to && x.at < renew + STEP);
            assert!(early.is_none(), "the pass fork let switch {i} from {} onto {} go ahead before {renew}", m.from, m.to);
        }
    }
    let mut seen: Vec<usize> = batches.iter().flat_map(|b| b.members.iter().map(|x| x.0)).collect();
    seen.sort_unstable();
    let want: Vec<usize> = before.iter().copied().filter(|&i| before.iter().any(|&j| l.moved[j].lapse && pass(j) == pass(i))).collect();
    assert_eq!(seen, want, "the batches do not hold every switch of a tagged pass once");
    assert!(batches.iter().any(|b| b.members.len() > 1), "no batch has two switches in the run");
    assert!(batches.iter().any(|b| b.members.iter().any(|&(i, _)| !l.moved[i].lapse)), "no batch holds an untagged switch in the run");
}

/// The test needs a planner run with a lapse-use group of more than one
/// switch and a pass batch with two lapse-use switches.  1004 is the
/// first seed from 1000 up whose run has both and whose debug run of the
/// test costs no more than seed 1000's did: 1002 and 1003 have both but
/// take longer, 1002 half again as long, which brings the test near the
/// CI runner's limit.  It moves when the planner's path does.
const GROUP_VERDICT_SEED: u64 = 1004;

#[test]
fn a_group_verdict_reaches_every_member() {
    let r = grouped(GROUP_VERDICT_SEED, PLANNER, World::BASE);
    let moved = verdicts(&r);
    let mut want = vec![[false; 3]; moved.len()];
    for g in &r.groups {
        let used = g.lapse - lapsed(&r.l, g.to, g.renew) > AVERTS;
        for &i in &g.members {
            want[i][2] = used;
        }
    }
    for b in &r.batches {
        let f = batch_fork(b, &r.l);
        for &(i, renew) in &b.members {
            let to = r.l.moved[i].to;
            want[i][1] = r.l.moved[i].lapse && lapsed(&f, to, renew) - lapsed(&r.l, to, renew) > AVERTS;
        }
    }
    for (i, a) in r.alone.iter().enumerate() {
        want[i][0] = a.is_some_and(|(renew, lapse)| lapse - lapsed(&r.l, r.l.moved[i].to, renew) > AVERTS);
    }
    for (i, (m, used)) in moved.iter().enumerate() {
        assert!(m.lapse || used.iter().all(|u| !u), "untagged switch {i} reads lapse-use");
        assert_eq!(*used, want[i], "switch {i} onto {} at {} does not carry its groups' verdicts", m.to, m.at);
    }
    assert!(
        r.groups.iter().any(|g| g.members.len() > 1 && g.lapse - lapsed(&r.l, g.to, g.renew) > AVERTS),
        "no lapse-use group has more than one member in the run"
    );
    assert!(
        r.batches.iter().any(|b| b.members.iter().filter(|&&(i, _)| want[i][1]).count() > 1),
        "no pass batch has two lapse-use switches in the run"
    );
}

#[test]
fn todays_switches_are_each_their_own_pass() {
    let r = grouped(1000, TODAY, World::BASE);
    assert!(r.batches.is_empty(), "today's rule formed a batch");
    let moved = verdicts(&r);
    assert!(moved.iter().any(|(m, u)| m.lapse && u[0]), "no lapse-use switch of today's in the run");
    for (m, u) in &moved {
        assert!(m.pass.is_none(), "a switch of today's carries a pass");
        assert_eq!(u[0], u[1], "today's switch at {} reads differently alone and as its pass", m.at);
    }
}
