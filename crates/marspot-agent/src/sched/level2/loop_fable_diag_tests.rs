//! Diagnostic: the restricted window lapse charged in the closed loop,
//! renewal by renewal.  Per counted renewal whose charge is not zero
//! (`FDRN`: what the charge falls by without that lapse), the switches
//! onto and off the account in its period (`FDSW`) and every step a
//! restricted pane was short in it (`FDSH`: the pane, its account, what
//! the renewing account still held then).  `FDSEED` sums a run.

use super::Limits;
use super::loop_diag::{self, REFUSED, SWITCHES};
use super::loop_kinds::World;
use super::loop_match::matched;
use super::loop_price::Pricing;
use super::loop_run::Loop;
use super::loop_world::{Policy, STEP, WEEK, Weeks};

const PLANNER: Policy = Policy::Planner { bias: 1.0, short: 1.0, shell: false };

struct Snap {
    /// Per account `(r, f)`, per pane its account, before the step.
    acc: Vec<(f64, f64)>,
    on: Vec<u8>,
}

fn one(seed: u64, policy: Policy, world: World) {
    let mut l = Loop::new(seed, Weeks { drive: [policy; 2], from: WEEK }, Limits::STEADY, Pricing::Fixed, world);
    loop_diag::reset(true);
    let mut snaps: Vec<Snap> = Vec::new();
    // counted renewals in the gauge's order: at, id, r, f
    let mut ren: Vec<(i64, u8, f64, f64)> = Vec::new();
    while !l.done() {
        let now = l.now;
        for (q, renew) in &l.acc {
            if now >= *renew && now >= WEEK {
                ren.push((now, q.id, q.r, q.f));
            }
        }
        snaps.push(Snap { acc: l.acc.iter().map(|(q, _)| (q.r, q.f)).collect(), on: l.panes.iter().map(|p| p.on).collect() });
        l.step();
    }
    let w = l.week();
    let (short, lapses) = l.gauge().fable_parts();
    assert_eq!(lapses.len(), ren.len(), "renewals logged apart");
    let total = matched(short, lapses);
    let sw = SWITCHES.with(|s| s.borrow().clone());
    let rf = REFUSED.with(|s| s.borrow().clone());
    let restricted: Vec<bool> = l.panes.iter().map(|p| p.restricted).collect();
    println!("FDSEED,{seed},{:.4},{:.4},{:.4},{},{}", 100.0 * w.lapse_f_charged, 100.0 * w.fable_lapsed, 100.0 * total, w.refusals, world.name);
    for (i, (at, id, r, f)) in ren.iter().enumerate() {
        let lp = lapses[i];
        if lp.amount <= 1e-12 {
            continue;
        }
        let mut rest = lapses.to_vec();
        rest.remove(i);
        let marginal = total - matched(short, &rest);
        let (a, b) = lp.span[0];
        let short_r: f64 = short[a..b.min(short.len())].iter().map(|x| x[0]).sum();
        println!("FDRN,{seed},P{id},{:.1},{:.4},{:.4},{:.4},{:.4},{:.4}", *at as f64 / 3600.0, 100.0 * r, 100.0 * f, 100.0 * lp.amount, 100.0 * short_r, 100.0 * marginal);
        if marginal <= 1e-9 {
            continue;
        }
        let start = (a as i64) * STEP;
        for s in sw.iter().filter(|s| s.at >= start && s.at < *at) {
            let from = snaps[(s.at / STEP) as usize].on[s.k];
            if from == *id || s.to == *id {
                println!("FDSW,{seed},P{id},{:.2},pane{},P{from}->P{},{}", s.at as f64 / 3600.0, s.k, s.to, if from == *id { "off" } else { "onto" });
            }
        }
        for x in rf.iter().filter(|x| x.at >= start && x.at < *at && restricted[x.k]) {
            println!("FDRF,{seed},P{id},{:.2},pane{},on P{},pending {}", x.at as f64 / 3600.0, x.k, x.on, x.pending);
        }
        // restricted short steps in the span, run together
        let mut run: Option<(usize, usize)> = None;
        let emit = |(s0, s1): (usize, usize)| {
            let sn = &snaps[s0];
            let j = (*id - 1) as usize;
            let amt: f64 = short[s0..s1].iter().map(|x| x[0]).sum();
            println!(
                "FDSH,{seed},P{id},{:.2}-{:.2},{:.4},on {:?},P{id} r {:.3} f {:.3}",
                (s0 as i64 * STEP) as f64 / 3600.0,
                (s1 as i64 * STEP) as f64 / 3600.0,
                100.0 * amt,
                sn.on.iter().zip(&restricted).filter(|(_, r)| **r).map(|(o, _)| *o).collect::<Vec<u8>>(),
                100.0 * sn.acc[j].0,
                100.0 * sn.acc[j].1
            );
        };
        for (s, x) in short.iter().enumerate().take(b).skip(a) {
            if x[0] > 1e-12 {
                run = Some(run.map_or((s, s + 1), |(s0, _)| (s0, s + 1)));
            } else if let Some(r0) = run.take() {
                emit(r0);
            }
        }
        if let Some(r0) = run {
            emit(r0);
        }
    }
}

#[test]
#[ignore = "diagnosis: forty two-week runs of the planner (DIAG_POLICY=today: today's rule; DIAG_WORLD=pure|slack); run with --release -- --ignored --nocapture"]
fn diag_fable_charge_lines() {
    let seeds: Vec<u64> = match std::env::var("DIAG_SEEDS").as_deref() {
        Ok(s) if !s.is_empty() => s.split(',').filter_map(|x| x.parse().ok()).collect(),
        _ => (1000..1020).chain(7000..7020).collect(),
    };
    let policy = if std::env::var("DIAG_POLICY").as_deref() == Ok("today") { Policy::Today { bias: 1.0 } } else { PLANNER };
    let world = match std::env::var("DIAG_WORLD").as_deref() {
        Ok("pure") => World::PURE,
        Ok("slack") => World::SLACK,
        _ => World::BASE,
    };
    for seed in seeds {
        one(seed, policy, world);
    }
}
