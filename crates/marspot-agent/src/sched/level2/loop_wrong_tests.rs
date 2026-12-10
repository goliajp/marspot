//! Diagnostic: why a pane a planner switch moved is
//! refused on its target within a day, in the closed loop's counted
//! week (the second; the first with `DIAG_WEEK=1`).
//!
//! For each such refusal the plan in force at the switch (the last
//! search before it) is read back: whether its run at the level, or at
//! the high band, refused the pane on that target; else which use the
//! plan did not expect there ran the target out between the search and
//! the refusal: the moved pane's own beyond its level, the other panes
//! the plan put there beyond theirs, panes the plan did not put there,
//! or the reading the plan started from above the truth.

use super::loop_diag::{self, REFUSED, SWITCHES};
use super::loop_kinds::World;
use super::loop_world::{Policy, STEP, WEEK, run_in};
use super::loop_wrong::{self, CONTRAST, OUT, PLANS, PlanRec, USE, Use};
use super::H2;

const PLANNER: Policy = Policy::Planner { bias: 1.0, short: 1.0, shell: false };
const SPAN: i64 = 24 * 3600;

/// The week read: `DIAG_WEEK=1` the first, else the second.
fn counted(at: i64) -> bool {
    let first = std::env::var("DIAG_WEEK").as_deref() == Ok("1");
    (at < WEEK) == first
}

struct Run {
    sw: Vec<loop_diag::Switched>,
    rf: Vec<loop_diag::Refused>,
    plans: Vec<PlanRec>,
    used: Vec<Use>,
    out: Vec<(i64, usize, bool)>,
    contrast: Vec<(i64, [f64; 9])>,
}

fn one(seed: u64, world: World, policy: Policy) -> Run {
    loop_diag::reset(true);
    loop_wrong::reset();
    run_in(seed, policy, world);
    let r = Run { sw: SWITCHES.with(|s| s.take()), rf: REFUSED.with(|s| s.take()), plans: PLANS.with(|s| s.take()), used: USE.with(|s| s.take()), out: OUT.with(|s| s.take()), contrast: CONTRAST.with(|s| s.take()) };
    loop_diag::reset(false);
    loop_wrong::reset();
    r
}

/// The account pane `k` is on at `h` hours after the search, as the plan has it.
fn at(p: &PlanRec, k: usize, h: f64) -> u8 {
    p.path[k].1.iter().filter(|x| x.0 <= h + 1e-9).map(|x| x.1).next_back().unwrap_or(p.path[k].0)
}

/// The band's first refusal of pane `k` falls on account `to`.
fn foreseen(p: &PlanRec, band: usize, k: usize, to: u8) -> bool {
    p.refused[band].iter().find(|r| r.0 == k).is_some_and(|r| r.1 <= H2 && at(p, k, r.1) == to)
}

#[derive(Default, Clone, Copy, Debug)]
struct T {
    n: f64,
    no_plan: f64,
    level: f64,
    high: f64,
    moved: f64,
    others: f64,
    arrivals: f64,
    read: f64,
    none: f64,
    window: f64,
    /// Unforeseen: the parts summed, points.
    ex: [f64; 4],
    /// Every counted-week switch: its plan refuses the pane on the target at the level, at the high band only.
    sw: f64,
    sw_level: f64,
    sw_high: f64,
    /// Of `level` and `sw_level`: the switch's plan said it averts the pane's own refusal.
    level_own: f64,
    /// Of the switches the level run refuses on the target: the target
    /// renews inside the horizon, within 72 h after it, later; and the
    /// claim's plan deltas summed (`loop_diag::Claim::d`).
    sw_renew: [f64; 3],
    sw_d: [f64; 9],
    sw_d_n: f64,
    sw_level_own: f64,
    /// Moved pane's realised restricted+plain use over its level, summed, for the unforeseen.
    rate: [f64; 2],
    /// Every refusal of the week: a first switch off pending with its
    /// window shut, open; on the target of the pane's last switch within a
    /// day, later; elsewhere after a switch; after an earlier refusal,
    /// moved or not; never moved.
    all: [f64; 7],
    /// Target refusals by hours since the move: <1, 1-3, 3-6, 6-12, 12-24, 24-48, 48+.
    since: [f64; 7],
    /// Of target refusals (<24 h, later): the last plan before it ran it
    /// at the level, the high band only, neither; the pane alone there in
    /// that plan; target renews after it <6 h, 6-24, 24-72, later.
    last_seen: [[f64; 3]; 2],
    alone: [f64; 2],
    /// Last plan: the pane has a hop; else refused at the level anywhere; at the high band; neither.
    last_kind: [[f64; 4]; 2],
    last_gap: [f64; 2],
    renew_b: [[f64; 4]; 2],
    /// Every refusal of the week by pane, and by what ran out: the
    /// restricted window, the week.
    pane: [f64; 8],
    out: [f64; 2],
    /// Searches of the week: `loop_wrong::CONTRAST` summed.
    contrast: [f64; 9],
}

fn tally(r: &Run) -> T {
    let mut t = T::default();
    let plan_before = |at: i64| r.plans.iter().rev().find(|p| p.now <= at);
    for (_, c) in r.contrast.iter().filter(|c| counted(c.0)) {
        for (a, b) in t.contrast.iter_mut().zip(c) {
            *a += b;
        }
    }
    for s in r.sw.iter().filter(|s| counted(s.at)) {
        let Some(p) = plan_before(s.at) else { continue };
        t.sw += 1.0;
        if foreseen(p, 0, s.k, s.to) {
            t.sw_level += 1.0;
            t.sw_level_own += f64::from(u8::from(s.claim.is_some_and(|c| c.own_at.is_some())));
            let h = p.renew[usize::from(s.to - 1)] - (s.at - p.now) as f64 / 3600.0;
            t.sw_renew[if h < H2 { 0 } else if h < 4.0 * H2 { 1 } else { 2 }] += 1.0;
            if let Some(c) = s.claim {
                t.sw_d_n += 1.0;
                for (a, b) in t.sw_d.iter_mut().zip(c.d) {
                    *a += b;
                }
            }
        } else if foreseen(p, 1, s.k, s.to) {
            t.sw_high += 1.0;
        }
    }
    for x in r.rf.iter().filter(|x| counted(x.at)) {
        let s = r.sw.iter().rfind(|s| s.k == x.k && s.at < x.at);
        let f = r.rf.iter().rfind(|y| y.k == x.k && y.at < x.at);
        // every refusal: pending switch, on the last switch's target within
        // a day, later, elsewhere, after an earlier refusal, never moved
        let last_sw = s.filter(|s| f.is_none_or(|f| f.at < s.at));
        let c = if x.pending == 1 { 0 } else if x.pending == 2 { 1 } else if let Some(s) = last_sw {
            if s.to == x.on && x.at - s.at < SPAN { 2 } else if s.to == x.on { 3 } else { 4 }
        } else if f.is_some() { 5 } else { 6 };
        t.all[c] += 1.0;
        t.pane[x.k] += 1.0;
        t.out[usize::from(!r.out.iter().any(|o| o.0 == x.at && o.1 == x.k && o.2))] += 1.0;
        if let (2 | 3, Some(s)) = (c, last_sw) {
            let h = (x.at - s.at) as f64 / 3600.0;
            let b = [1.0, 3.0, 6.0, 12.0, 24.0, 48.0].iter().position(|&e| h < e).unwrap_or(6);
            t.since[b] += 1.0;
            let i = c - 2;
            if let Some(p) = r.plans.iter().rev().find(|p| p.now < x.at) {
                let h = (x.at - p.now) as f64 / 3600.0;
                let near = |band: usize| p.refused[band].iter().any(|r| r.0 == x.k && (r.1 - h).abs() < 1.0);
                let any = |band: usize| p.refused[band].iter().any(|r| r.0 == x.k);
                let hop = !p.path[x.k].1.is_empty();
                t.last_seen[i][if near(0) { 0 } else if near(1) { 1 } else { 2 }] += 1.0;
                t.last_kind[i][if hop { 0 } else if any(0) { 1 } else if any(1) { 2 } else { 3 }] += 1.0;
                t.last_gap[i] += h;
                t.alone[i] += f64::from(u8::from((0..p.path.len()).all(|q| q == x.k || at(p, q, h) != x.on)));
                let r = p.renew[usize::from(x.on - 1)] - h;
                t.renew_b[i][[6.0, 24.0, 72.0].iter().position(|&e| r < e).unwrap_or(3)] += 1.0;
            }
        }
        if x.pending != 0 {
            continue;
        }
        let Some(s) = s.filter(|s| s.to == x.on && x.at - s.at < SPAN && f.is_none_or(|f| f.at < s.at)) else { continue };
        let Some(p) = plan_before(s.at) else { continue };
        t.n += 1.0;
        let window = r.out.iter().any(|o| o.0 == x.at && o.1 == x.k && o.2);
        t.window += f64::from(u8::from(window));
        if !p.path[x.k].1.iter().any(|h| h.1 == x.on) {
            t.no_plan += 1.0;
            continue;
        }
        if foreseen(p, 0, x.k, x.on) {
            t.level += 1.0;
            t.level_own += f64::from(u8::from(s.claim.is_some_and(|c| c.own_at.is_some())));
            continue;
        }
        if foreseen(p, 1, x.k, x.on) {
            t.high += 1.0;
            continue;
        }
        // use the plan expected on the target from the search to the refusal, by pane, at the level
        let cls = |a: f64, b: f64| if window { a } else { a + b };
        let mut planned = [0.0; 8];
        let mut step = p.now;
        while step < x.at {
            let h = (step - p.now) as f64 / 3600.0;
            for (k, pl) in planned.iter_mut().enumerate() {
                if at(p, k, h) == x.on {
                    let sp = p.speed[k][0];
                    *pl += cls(sp[0], sp[1]) * STEP as f64 / 3600.0;
                }
            }
            step += STEP;
        }
        let (mut moved, mut arrivals) = (-planned[x.k], 0.0);
        let mut others = planned[x.k] - planned.iter().sum::<f64>();
        let mut own = 0.0;
        for u in r.used.iter().filter(|u| u.0 >= p.now && u.0 < x.at && u.2 == x.on) {
            let h = (u.0 - p.now) as f64 / 3600.0;
            let v = cls(u.3, u.4);
            if at(p, u.1, h) != x.on {
                arrivals += v;
            } else if u.1 == x.k {
                moved += v;
                own += v;
            } else {
                others += v;
            }
        }
        let j = usize::from(x.on - 1);
        let read = p.read[j][usize::from(window)] - p.truth[j][usize::from(window)];
        let parts = [moved, others, arrivals, read];
        for (e, v) in t.ex.iter_mut().zip(parts) {
            *e += v;
        }
        t.rate[0] += own;
        t.rate[1] += planned[x.k];
        let top = (0..4).max_by(|&a, &b| parts[a].total_cmp(&parts[b])).unwrap_or(0);
        if parts[top] <= 0.0 {
            t.none += 1.0;
        } else {
            *[&mut t.moved, &mut t.others, &mut t.arrivals, &mut t.read][top] += 1.0;
        }
    }
    t
}

fn sum_i(ts: &[T], i: usize) -> f64 {
    ts.iter().map(|t| t.all[i]).sum()
}

#[test]
#[ignore = "diagnosis: 40 two-week runs per world"]
fn diag_wrong_target() {
    let seeds: Vec<u64> = (1000..1020).chain(7000..7020).collect();
    let worlds = match std::env::var("DIAG_WORLDS").as_deref() {
        Ok("all") => vec![World::OLD, World::BASE, World::PURE, World::SLACK],
        Ok("pure") => vec![World::PURE],
        _ => vec![World::SLACK],
    };
    for world in worlds {
        let today: Vec<T> = std::thread::scope(|sc| {
            let h: Vec<_> = seeds.iter().map(|&k| sc.spawn(move || tally(&one(k, world, Policy::Today { bias: 1.0 })))).collect();
            h.into_iter().map(|h| h.join().expect("ran")).collect()
        });
        let n = seeds.len() as f64;
        let all: Vec<String> = (0..7).map(|i| format!("{:.2}", sum_i(&today, i) / n)).collect();
        println!("{w}: TODAY all refusals by cause (pending shut, pending open, target <24h, target later, elsewhere after a switch, after an earlier refusal, never moved) {}", all.join(" "), w = world.name);
        let ts: Vec<T> = std::thread::scope(|sc| {
            let h: Vec<_> = seeds.iter().map(|&k| sc.spawn(move || tally(&one(k, world, PLANNER)))).collect();
            h.into_iter().map(|h| h.join().expect("ran")).collect()
        });
        for (k, (a, b)) in seeds.iter().zip(today.iter().zip(&ts)) {
            let f = |t: &T| t.all.iter().map(|v| format!("{v:.0}")).collect::<Vec<_>>().join(",");
            println!("DIAGSEED,{},{k},today,{}", world.name, f(a));
            println!("DIAGSEED,{},{k},planner,{}", world.name, f(b));
            let g = |t: &T| t.pane.iter().chain(&t.out).map(|v| format!("{v:.0}")).collect::<Vec<_>>().join(",");
            println!("DIAGPANE,{},{k},today,{}", world.name, g(a));
            println!("DIAGPANE,{},{k},planner,{}", world.name, g(b));
        }
        let sum = |f: fn(&T) -> f64| ts.iter().map(f).sum::<f64>() / n;
        println!(
            "{w}: wrong-target refusals {:.2}/seed-week (restricted window out {:.2}); not in the plan {:.2}; plan's level run refused it there {:.2} (switch aimed at the pane's own refusal {:.2}); only its high-band run {:.2}; neither {:.2}: moved pane over its level {:.2}, other planned panes over theirs {:.2}, panes the plan did not put there {:.2}, reading above truth {:.2}, no part positive {:.2}",
            sum(|t| t.n), sum(|t| t.window), sum(|t| t.no_plan), sum(|t| t.level), sum(|t| t.level_own), sum(|t| t.high),
            sum(|t| t.moved + t.others + t.arrivals + t.read + t.none),
            sum(|t| t.moved), sum(|t| t.others), sum(|t| t.arrivals), sum(|t| t.read), sum(|t| t.none),
            w = world.name
        );
        let all: Vec<String> = (0..7).map(|i| format!("{:.2}", sum_i(&ts, i) / n)).collect();
        let con: Vec<String> = (0..9).map(|i| format!("{:.2}", ts.iter().map(|t| t.contrast[i]).sum::<f64>() / n)).collect();
        println!("{w}: CONTRAST searches, differ, money plan's target refusals, idle refuses the pane earlier/same hour or later/never, ranked less money refusals, money pts, ranked moves nobody: {}", con.join(" "), w = world.name);
        let since: Vec<String> = (0..7).map(|i| format!("{:.2}", ts.iter().map(|t| t.since[i]).sum::<f64>() / n)).collect();
        let since_t: Vec<String> = (0..7).map(|i| format!("{:.2}", today.iter().map(|t| t.since[i]).sum::<f64>() / n)).collect();
        println!("{w}: target refusals by hours since the move (<1, 1-3, 3-6, 6-12, 12-24, 24-48, 48+) planner {} today {}", since.join(" "), since_t.join(" "), w = world.name);
        let f3 = |g: &dyn Fn(&T) -> Vec<f64>| -> String { let m = g(&ts[0]).len(); (0..m).map(|j| format!("{:.2}", ts.iter().map(|t| g(t)[j]).sum::<f64>() / n)).collect::<Vec<_>>().join(" ") };
        for i in 0..2 {
            let seen: f64 = ts.iter().map(|t| t.last_seen[i].iter().sum::<f64>()).sum::<f64>().max(1.0);
            let gap = ts.iter().map(|t| t.last_gap[i]).sum::<f64>() / seen;
            println!("{w}: target refusals class {i}: last plan saw it level/high/neither {}; last plan has a hop for it/refuses it at the level/at the high band/neither {}; mean hours from the last plan {gap:.2}; alone {}; target renews after it <6h/6-24/24-72/later {}", f3(&|t: &T| t.last_seen[i].to_vec()), f3(&|t: &T| t.last_kind[i].to_vec()), f3(&|t: &T| vec![t.alone[i]]), f3(&|t: &T| t.renew_b[i].to_vec()), w = world.name);
        }
        println!("{w}: all refusals by cause (pending shut, pending open, target <24h, target later, elsewhere after a switch, after an earlier refusal, never moved) {}", all.join(" "), w = world.name);
        let ex = [0, 1, 2, 3].map(|i| ts.iter().map(|t| t.ex[i]).sum::<f64>() * 100.0);
        let m = sum(|t| t.moved + t.others + t.arrivals + t.read + t.none).max(1e-9) * n;
        println!(
            "{w}: neither, mean parts per refusal (points): moved {:.2} others {:.2} unplanned {:.2} read {:.2}; moved pane used {:.2}x its level",
            ex[0] / m, ex[1] / m, ex[2] / m, ex[3] / m,
            ts.iter().map(|t| t.rate[0]).sum::<f64>() / ts.iter().map(|t| t.rate[1]).sum::<f64>().max(1e-12),
            w = world.name
        );
        println!(
            "{w}: counted-week switches {:.2}/seed; plan refuses the pane on its target at the level {:.2} (aimed at its own refusal {:.2}), at the high band only {:.2}",
            sum(|t| t.sw), sum(|t| t.sw_level), sum(|t| t.sw_level_own), sum(|t| t.sw_high), w = world.name
        );
        let m = ts.iter().map(|t| t.sw_d_n).sum::<f64>().max(1.0);
        let d: Vec<String> = (0..9).map(|i| format!("{:.2}", 100.0 * ts.iter().map(|t| t.sw_d[i]).sum::<f64>() / m)).collect();
        println!(
            "{w}: those, target renews inside the horizon {:.2}, within 72 h after {:.2}, later {:.2}; mean plan delta without less with (lapsed, lapse_after, -left, pi*reserve, rewrite+lost, refused, unserved, money pts; eff h) {}",
            sum(|t| t.sw_renew[0]), sum(|t| t.sw_renew[1]), sum(|t| t.sw_renew[2]), d.join(" "), w = world.name
        );
    }
}
