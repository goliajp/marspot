//! Diagnostic: one seed's counted week refusal by refusal under both
//! policies (`DIAG_SEED`, default 1001; `DIAG_SHELL=1` drives the
//! planner as the shell; `DIAG_SALT` picks the reading errors' stream,
//! default 0, the gate's).  For each refusal: when, pane, account, what
//! ran out, the account as it was, the pane's last switch, where the
//! refusal sent it, and for the planner the last plan before it: the
//! pane's path, whether its runs refused the pane, the account as read.

use super::loop_diag::{self, REFUSED, SWITCHES};
use super::loop_kinds::World;
use super::loop_world::{Policy, STEP, WEEK, run_in};
use super::loop_wrong::{self, OUT, PLANS, USE};

fn h(at: i64) -> f64 {
    (at - WEEK) as f64 / 3600.0
}

fn one(seed: u64, policy: Policy, name: &str) {
    loop_diag::reset(true);
    loop_wrong::reset();
    let w = run_in(seed, policy, World::BASE);
    let (sw, rf, plans, used, out) = (SWITCHES.with(|s| s.take()), REFUSED.with(|s| s.take()), PLANS.with(|s| s.take()), USE.with(|s| s.take()), OUT.with(|s| s.take()));
    loop_diag::reset(false);
    loop_wrong::reset();
    println!("WEEK {name} seed {seed}: refusals {} switches {} total {:.2}", w.refusals, w.switches, 100.0 * w.total);
    let on_at = |k: usize, at: i64| used.iter().find(|u| u.0 == at && u.1 == k).map(|u| u.2);
    for s in sw.iter().filter(|s| s.at >= WEEK - 48 * 3600) {
        println!("WEEK {name} switch {:+.2}h pane {} {:?} -> {} own_at {:?}", h(s.at), s.k, on_at(s.k, s.at - STEP), s.to, s.claim.and_then(|c| c.own_at));
    }
    for r in rf.iter().filter(|r| r.at >= WEEK) {
        let window = out.iter().find(|o| o.0 == r.at && o.1 == r.k).map(|o| o.2);
        let last = sw.iter().rev().find(|s| s.k == r.k && s.at <= r.at).map(|s| (h(s.at), s.to));
        let prev = rf.iter().rev().find(|x| x.k == r.k && x.at < r.at).map(|x| (h(x.at), x.on));
        let since: Vec<u8> = { let mut v: Vec<u8> = Vec::new(); for u in used.iter().filter(|u| u.1 == r.k && u.0 >= r.at - 72 * 3600 && u.0 <= r.at) { if v.last() != Some(&u.2) { v.push(u.2); } } v };
        let with: Vec<usize> = (0..8).filter(|&k| k != r.k && on_at(k, r.at) == Some(r.on)).collect();
        let day: f64 = used.iter().filter(|u| u.2 == r.on && u.0 > r.at - 24 * 3600 && u.0 <= r.at).map(|u| u.3 + u.4).sum();
        let own: f64 = used.iter().filter(|u| u.1 == r.k && u.2 == r.on && u.0 > r.at - 24 * 3600 && u.0 <= r.at).map(|u| u.3 + u.4).sum();
        println!(
            "WEEK {name} refusal {:+.2}h pane {} on {} window_left {:?} pending {} last switch {:?} earlier refusal {:?} accounts over 72h {:?} next {:?} others there {:?} account used 24h {:.2} by the pane {:.2}",
            h(r.at), r.k, r.on, window, r.pending, last, prev, since, on_at(r.k, r.at + STEP), with, 100.0 * day, 100.0 * own
        );
        let n: usize = std::env::var("DIAG_PLANS").ok().and_then(|s| s.parse().ok()).unwrap_or(14);
        let mut before: Vec<_> = plans.iter().rev().filter(|p| p.now < r.at).take(n).collect();
        before.reverse();
        for p in before {
            let j = usize::from(r.on) - 1;
            let f = |b: usize| p.refused[b].iter().filter(|x| x.0 == r.k).map(|x| format!("{:.1}", x.1)).collect::<Vec<_>>().join(",");
            let there: Vec<usize> = (0..8).filter(|&k| p.path[k].0 == r.on).collect();
            let level: f64 = there.iter().map(|&k| p.speed[k][0][0] + p.speed[k][0][1]).sum();
            let high: f64 = there.iter().map(|&k| p.speed[k][1][0] + p.speed[k][1][1]).sum();
            let all = |b: usize| p.refused[b].iter().map(|x| format!("{}@{:.1}", x.0, x.1)).collect::<Vec<_>>().join(",");
            println!(
                "WEEK {name}   plan {:+.2}h: pane on {} path {:?}; level refuses it at [{}], high [{}]; own level {:.2} high {:.2} pts/h; account {} read {:.3?} truth {:.3?} renews {:.1}h, panes there {:?} level {:.2} high {:.2} pts/h; all paths {:?}; all refused level [{}] high [{}]",
                h(p.now), p.path[r.k].0, p.path[r.k].1, f(0), f(1), 100.0 * (p.speed[r.k][0][0] + p.speed[r.k][0][1]), 100.0 * (p.speed[r.k][1][0] + p.speed[r.k][1][1]), r.on, p.read[j], p.truth[j], p.renew[j], there, 100.0 * level, 100.0 * high,
                p.path.iter().map(|x| format!("{}{}", x.0, x.1.iter().map(|y| format!(">{}@{:.1}", y.1, y.0)).collect::<String>())).collect::<Vec<_>>().join(" "), all(0), all(1)
            );
        }
        if let Some(p) = plans.iter().rev().find(|p| p.now < r.at) {
            println!("WEEK {name}   accounts read [week, window] {:.2?} renew {:.0?}", p.read, p.renew);
        }
    }
}

#[test]
#[ignore = "diagnosis: one seed's counted week, refusal by refusal"]
fn diag_week_refusals() {
    let seed = std::env::var("DIAG_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(1001);
    let shell = std::env::var("DIAG_SHELL").as_deref() == Ok("1");
    super::loop_run::READ_SALT.set(std::env::var("DIAG_SALT").ok().and_then(|s| s.parse().ok()).unwrap_or(0));
    one(seed, Policy::Today { bias: 1.0 }, "today");
    one(seed, Policy::Planner { bias: 1.0, short: 1.0, shell }, "planner");
}

/// The same seed's week on other reading errors (each account read a
/// point off at most either way, as in every run): today's refusals and
/// the planner's, hourly and as the shell, per salt; salt 0 is the gate's.
#[test]
#[ignore = "diagnosis: one seed's counted week on 24 streams of reading errors"]
fn diag_week_read_errors() {
    let seed: u64 = std::env::var("DIAG_SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(1001);
    let run = |salt: u64, policy: Policy| {
        super::loop_run::READ_SALT.set(salt);
        run_in(seed, policy, World::BASE).refusals
    };
    let rows: Vec<[usize; 3]> = std::thread::scope(|sc| {
        let h: Vec<_> = (0..24u64)
            .map(|salt| sc.spawn(move || [run(salt, Policy::Today { bias: 1.0 }), run(salt, Policy::Planner { bias: 1.0, short: 1.0, shell: false }), run(salt, Policy::Planner { bias: 1.0, short: 1.0, shell: true })]))
            .collect();
        h.into_iter().map(|h| h.join().expect("ran")).collect()
    });
    let over = |t: usize, p: usize| p as f64 > t as f64 + (2.0 * (t as f64).sqrt()).max(2.0);
    for (salt, r) in rows.iter().enumerate() {
        println!("READERR seed {seed} salt {salt}: today {} planner {} as the shell {}; over the week's bar: {} {}", r[0], r[1], r[2], over(r[0], r[1]), over(r[0], r[2]));
    }
    let n = rows.len() as f64;
    let mean = |i: usize| rows.iter().map(|r| r[i] as f64).sum::<f64>() / n;
    let sd = |i: usize| (rows.iter().map(|r| (r[i] as f64 - mean(i)).powi(2)).sum::<f64>() / (n - 1.0)).sqrt();
    println!(
        "READERR seed {seed}: today mean {:.2} sd {:.2}, planner mean {:.2} sd {:.2}, as the shell mean {:.2} sd {:.2}; over the bar hourly {} of {}, as the shell {}",
        mean(0), sd(0), mean(1), sd(1), mean(2), sd(2),
        rows.iter().filter(|r| over(r[0], r[1])).count(), rows.len(), rows.iter().filter(|r| over(r[0], r[2])).count()
    );
}
