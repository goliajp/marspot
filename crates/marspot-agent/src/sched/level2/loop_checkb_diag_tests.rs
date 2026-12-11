//! Diagnostic for check B: every switch and refusal of a run, one line
//! each, with what the fork shows of a switch tagged lapse and what the
//! plan claimed of it.  Lines start `CBSW` and `CBRF`; `DIAG_WORLDS`
//! picks the worlds as `loop_wrong_tests` does.
//!
//! A `CBGR` line per target renewal that switches tagged lapse aimed
//! at: a second fork, from before the first of them, holds every resting
//! switch onto that target until it renews (a move a refusal forces can
//! still land there, so this is not a full hold).  When the target lapses
//! more there,
//! the tagged switches onto it are lapse-use as a group even where the
//! fork of a single one shows another pane taking its place.

use super::Limits;
use super::loop_diag::{self, REFUSED, SWITCHES};
use super::loop_kinds::World;
use super::loop_price::Pricing;
use super::loop_run::Loop;
use super::loop_world::{Policy, STEP, WEEK, Weeks, speeds};
use super::loop_wrong::{self, OUT, PLANS};

const TODAY: Policy = Policy::Today { bias: 1.0 };
const PLANNER: Policy = Policy::Planner { bias: 1.0, short: 1.0, shell: false };

fn renew_of(l: &Loop, id: u8) -> i64 {
    l.acc.iter().find(|a| a.0.id == id).expect("account").1
}

fn r_of(l: &Loop, id: u8) -> f64 {
    l.acc.iter().find(|a| a.0.id == id).expect("account").0.r
}

fn lapsed(l: &Loop, id: u8, at: i64) -> f64 {
    l.renewed.iter().find(|r| r.0 == at && r.1 == id).map_or(-1.0, |r| r.2)
}

/// Per tagged switch the fork: lapse at the target's renewal, switches
/// onto the target by other panes before it, and whether the held pane
/// went there by another way.
struct Fork {
    i: usize,
    renew: i64,
    lapse: f64,
    others: usize,
    same_pane: bool,
    /// Switches the fork made from the step to the renewal.
    n: usize,
}

/// Per target renewal that tagged switches aimed at, the fork that held
/// every pane off the target from before the first of them.
struct Group {
    to: u8,
    renew: i64,
    first: i64,
    lapse: f64,
    /// Switches the fork made from that step to the renewal.
    n: usize,
}

/// The fork from `snap` holding every resting switch onto `to` until
/// `renew`; a refusal's move may still land there.
fn group_fork(snap: &Loop, to: u8, renew: i64, first: i64) -> Group {
    let mut f = snap.clone();
    for p in &mut f.panes {
        p.held = (renew + STEP, 0, to);
    }
    let n0 = f.moved.len();
    while f.now <= renew {
        f.step();
    }
    Group { to, renew, first, lapse: lapsed(&f, to, renew), n: f.moved.len() - n0 }
}

fn one(seed: u64, world: World, policy: Policy, name: &str) {
    let mut l = Loop::new(seed, Weeks { drive: [policy; 2], from: 0 }, Limits::STEADY, Pricing::Fixed, world);
    loop_diag::reset(true);
    loop_wrong::reset();
    let mut forks: Vec<Fork> = Vec::new();
    let mut groups: Vec<Group> = Vec::new();
    // per switch: true r of source and target before it, hours to their renewals
    let mut state: Vec<[f64; 6]> = Vec::new();
    while !l.done() {
        let snap = l.clone();
        let n = l.moved.len();
        loop_diag::ON.set(true);
        l.step();
        loop_diag::ON.set(false);
        for (i, m) in l.moved.iter().enumerate().skip(n) {
            let lasts = |id: u8| {
                let load: f64 = snap.panes.iter().enumerate().filter(|(q, p)| *q == m.k || (p.on == id && *q != m.k)).map(|(_, p)| speeds(p, snap.now)).map(|(a, b)| a + b).sum();
                // hours to empty; one that renews first does not empty
                let h = r_of(&snap, id) / load.max(1e-9);
                if h < (renew_of(&snap, id) - snap.now) as f64 / 3600.0 { h } else { 999.0 }
            };
            let best = snap.acc.iter().map(|a| a.0.id).filter(|&id| id != m.from).map(lasts).fold(0.0, f64::max);
            state.push([r_of(&snap, m.from), (renew_of(&snap, m.from) - snap.now) as f64 / 3600.0, r_of(&snap, m.to), (renew_of(&snap, m.to) - snap.now) as f64 / 3600.0, lasts(m.to), best]);
            if !m.lapse {
                continue;
            }
            let renew = renew_of(&l, m.to);
            if !groups.iter().any(|g| g.to == m.to && g.renew == renew) {
                groups.push(group_fork(&snap, m.to, renew, m.at));
            }
            let mut f = snap.clone();
            f.panes[m.k].held = (renew + STEP, m.from, m.to);
            let fn0 = f.moved.len();
            while f.now <= renew {
                f.step();
            }
            let onto: Vec<_> = f.moved[fn0..].iter().filter(|x| x.to == m.to && x.at < renew).collect();
            forks.push(Fork { i, renew, lapse: lapsed(&f, m.to, renew), others: onto.iter().filter(|x| x.k != m.k).count(), same_pane: onto.iter().any(|x| x.k == m.k), n: f.moved.len() - fn0 });
        }
    }
    let sw = SWITCHES.with(|s| s.take());
    let rf = REFUSED.with(|s| s.take());
    let plans = PLANS.with(|s| s.take());
    loop_diag::reset(false);
    let end = forks.iter().map(|f| f.renew).max().unwrap_or(0);
    let group_of = |m: &super::loop_run::Moved| groups.iter().find(|g| g.to == m.to && m.at >= g.first && m.at < g.renew);
    while l.now <= end {
        l.step();
    }
    for (i, m) in l.moved.iter().enumerate().take_while(|(_, m)| m.at < 2 * WEEK) {
        let fk = forks.iter().find(|f| f.i == i);
        let run_others = fk.map_or(0, |f| l.moved.iter().filter(|x| x.k != m.k && x.to == m.to && x.at > m.at && x.at < f.renew).count());
        let used = fk.is_some_and(|f| f.lapse - lapsed(&l, m.to, f.renew) > 1e-6);
        // when the pane next left the target: a switch, a refusal; hours
        let next_sw = l.moved.iter().find(|x| x.k == m.k && x.at > m.at).map(|x| (x.at - m.at) as f64 / 3600.0);
        let next_rf = rf.iter().find(|x| x.k == m.k && x.at >= m.at).filter(|x| x.on == m.to).map(|x| (x.at - m.at) as f64 / 3600.0);
        let claim = sw.iter().find(|s| s.at == m.at && s.k == m.k).and_then(|s| s.claim);
        let d = claim.map_or([f64::NAN; 9], |c| c.d);
        let st = state.get(i).copied().unwrap_or([f64::NAN; 6]);
        let g_used = if m.lapse { group_of(m).map_or(-1, |g| i64::from(u8::from(g.lapse - lapsed(&l, g.to, g.renew) > 1e-6))) } else { -1 };
        println!(
            "CBSW,{},{seed},{name},{:.3},{},{},{},{},{},{},{},{:.4},{:.4},{},{},{},{},{:.4},{:.2},{:.4},{:.2},{},{:.2},{:.2},{},{},{g_used}",
            world.name,
            m.at as f64 / 3600.0,
            m.k,
            m.from,
            m.to,
            u8::from(m.lapse),
            u8::from(used),
            claim.and_then(|c| c.own_at).map_or("-".into(), |x| format!("{x:.2}")),
            d.iter().map(|x| format!("{x:.4}")).collect::<Vec<_>>().join(";"),
            fk.map_or(f64::NAN, |f| f.lapse),
            fk.map_or(f64::NAN, |f| lapsed(&l, m.to, f.renew)),
            fk.map_or(-1, |f| f.others as i64),
            run_others,
            next_sw.map_or("-".into(), |x| format!("{x:.2}")),
            next_rf.map_or("-".into(), |x| format!("{x:.2}")),
            st[0],
            st[1],
            st[2],
            st[3],
            fk.map_or(-1, |f| i64::from(u8::from(f.same_pane))),
            st[4],
            st[5],
            fk.map_or(-1, |f| f.n as i64),
            fk.map_or(-1, |f| l.moved.iter().filter(|x| x.at >= m.at && x.at <= f.renew).count() as i64),
        );
    }
    for g in &groups {
        let run_n = l.moved.iter().filter(|x| x.at >= g.first && x.at <= g.renew).count();
        let onto: Vec<_> = l.moved.iter().enumerate().filter(|(_, x)| x.lapse && x.to == g.to && x.at >= g.first && x.at < g.renew).collect();
        let single = onto.iter().filter(|(i, x)| forks.iter().find(|f| f.i == *i).is_some_and(|f| f.lapse - lapsed(&l, x.to, f.renew) > 1e-6)).count();
        println!(
            "CBGR,{},{seed},{name},{},{:.3},{:.3},{:.4},{:.4},{run_n},{},{},{single}",
            world.name,
            g.to,
            g.first as f64 / 3600.0,
            g.renew as f64 / 3600.0,
            lapsed(&l, g.to, g.renew),
            g.lapse,
            g.n,
            onto.len(),
        );
    }
    for x in &rf {
        let prev_sw = l.moved.iter().rfind(|s| s.k == x.k && s.at < x.at);
        let prev_rf = rf.iter().rfind(|y| y.k == x.k && y.at < x.at);
        let (kind, since, prev_to) = match (prev_sw, prev_rf) {
            (Some(s), Some(f)) if f.at > s.at => ("refusal", (x.at - f.at) as f64 / 3600.0, f.on),
            (Some(s), _) => ("switch", (x.at - s.at) as f64 / 3600.0, s.from),
            (None, Some(f)) => ("refusal", (x.at - f.at) as f64 / 3600.0, f.on),
            (None, None) => ("never", x.at as f64 / 3600.0, 0),
        };
        let p = plans.iter().rev().find(|p| p.now < x.at);
        let detail = p.map_or(String::from("-"), |p| {
            let j = usize::from(x.on - 1);
            let h = (x.at - p.now) as f64 / 3600.0;
            let first = |band: usize| p.refused[band].iter().find(|r| r.0 == x.k).map_or(-1.0, |r| r.1);
            let window = OUT.with(|o| o.borrow().iter().any(|o| o.0 == x.at && o.1 == x.k && o.2));
            format!("{h:.2};{:.4};{:.4};{:.4};{:.4};{:.4};{:.4};{:.2};{:.2};{}", p.read[j][0], p.truth[j][0], p.read[j][1], p.truth[j][1], p.speed[x.k][0][0] + p.speed[x.k][0][1], p.speed[x.k][1][0] + p.speed[x.k][1][1], first(0), first(1), u8::from(window))
        });
        let (seen, alone, renew_h) = p.map_or((9, 9, f64::NAN), |p| {
            let h = (x.at - p.now) as f64 / 3600.0;
            let near = |band: usize| p.refused[band].iter().any(|r| r.0 == x.k && (r.1 - h).abs() < 1.0);
            let on_at = |q: usize| p.path[q].1.iter().filter(|y| y.0 <= h + 1e-9).map(|y| y.1).next_back().unwrap_or(p.path[q].0);
            let alone = (0..p.path.len()).all(|q| q == x.k || on_at(q) != x.on);
            (if near(0) { 0 } else if near(1) { 1 } else { 2 }, u8::from(alone), p.renew[usize::from(x.on - 1)] - h)
        });
        // the plan at the previous refusal: did it move the pane again
        let plan_at_prev = prev_rf.and_then(|f| plans.iter().find(|p| p.now >= f.at)).map(|p| {
            let hop = !p.path[x.k].1.is_empty();
            let foresaw = p.refused[0].iter().any(|r| r.0 == x.k);
            (u8::from(hop), u8::from(foresaw), p.read[usize::from(x.on - 1)][0], p.renew[usize::from(x.on - 1)])
        });
        println!(
            "CBRF,{},{seed},{name},{:.3},{},{},{},{kind},{since:.2},{prev_to},{seen},{alone},{renew_h:.2},{},{detail}",
            world.name,
            x.at as f64 / 3600.0,
            x.k,
            x.on,
            x.pending,
            plan_at_prev.map_or("-;-;-;-".into(), |(a, b, c, d)| format!("{a};{b};{c:.4};{d:.2}")),
        );
    }
    loop_wrong::reset();
}

#[test]
#[ignore = "diagnosis: 80 two-week runs per world with forks"]
fn diag_check_b_lines() {
    let seeds: Vec<u64> = (1000..1020).chain(7000..7020).collect();
    let worlds = match std::env::var("DIAG_WORLDS").as_deref() {
        Ok("all") => vec![World::BASE, World::PURE, World::SLACK],
        Ok("pure") => vec![World::PURE],
        Ok("slack") => vec![World::SLACK],
        _ => vec![World::BASE],
    };
    for world in worlds {
        std::thread::scope(|sc| {
            for &k in &seeds {
                sc.spawn(move || {
                    one(k, world, TODAY, "today");
                    one(k, world, PLANNER, "planner");
                });
            }
        });
    }
}
