//! The closed loop's measure in J's terms, per world, seed and policy.
//!
//! The report prints one row a week (points, counts) for today's rule
//! and the planner in every world on the forty seeds the bars use, for
//! a table of the planner's terms against today's.  The checks hold the
//! gauge to what it says: a lapse charged is never more than what
//! lapsed, a point lapsing is priced at no more than a point, and the
//! slack world parts the week lapsing from the Fable window lapsing.

use super::loop_kinds::World;
use super::loop_world::{Policy, Week, run_in};

const POLICIES: [(&str, Policy); 2] = [("today", Policy::Today { bias: 1.0 }), ("planner", Policy::Planner { bias: 1.0, short: 1.0, shell: false })];

fn row(world: &str, seed: u64, policy: &str, w: &Week) -> String {
    let pts = [
        w.money, w.lapsed, w.fable_lapsed, w.lapse_w, w.lapse_w_charged, w.lapse_f_charged, w.unmet, w.unmet_att, w.refusal_rw, w.switch_rw, w.credits, w.credits_unmet, w.lapse_priced, w.total_bare, w.total,
    ];
    let pts: Vec<String> = pts.iter().map(|x| format!("{:.6}", 100.0 * x)).collect();
    format!("TERMS,{world},{seed},{policy},{},{},{},{},{}", pts.join(","), w.refusals, w.refusals_r, w.switches, w.switches_r)
}

#[test]
#[ignore = "320 two-week runs: a few minutes in a debug build; run with --run-ignored"]
fn sched_level2_closed_loop_terms_report() {
    println!("TERMS,world,seed,policy,money_old,lapsed_old,fable_lapsed,lapse_w,lapse_w_charged,lapse_f_charged,unmet,unmet_att,refusal_rw,switch_rw,credits,credits_unmet,lapse_priced,total_bare,total,refusals,refusals_r,switches,switches_r");
    let seeds: Vec<u64> = (1000..1020).chain(7000..7020).collect();
    for world in [World::OLD, World::BASE, World::PURE, World::SLACK] {
        let rows: Vec<String> = std::thread::scope(|s| {
            let h: Vec<_> = seeds.iter().flat_map(|&k| POLICIES.iter().map(move |&(n, p)| (k, n, p))).map(|(k, n, p)| s.spawn(move || row(world.name, k, n, &run_in(k, p, world)))).collect();
            h.into_iter().map(|h| h.join().expect("a week ran")).collect()
        });
        for r in rows {
            println!("{r}");
        }
    }
}

#[test]
fn sched_level2_closed_loop_gauge_charges_no_more_than_lapsed() {
    let mut parted = false;
    for (world, seed) in [(World::BASE, 1000), (World::SLACK, 1001)] {
        for (name, p) in POLICIES {
            let w = run_in(seed, p, world);
            println!("{} {seed} {name}: {}", world.name, row(world.name, seed, name, &w));
            assert!(w.lapse_w_charged <= w.lapse_w + 1e-9, "{name}: week charged {} over lapsed {}", w.lapse_w_charged, w.lapse_w);
            assert!(w.lapse_f_charged <= w.fable_lapsed + 1e-9, "{name}: Fable charged {} over lapsed {}", w.lapse_f_charged, w.fable_lapsed);
            assert!(w.lapse_priced >= 0.0 && w.lapse_priced <= w.lapse_w + 1e-9, "{name}: week priced {} against lapsed {}", w.lapse_priced, w.lapse_w);
            assert!((w.total - w.total_bare - w.lapse_priced).abs() < 1e-12, "{name}: the total is not the bare total and the priced lapse");
            parted |= world == World::SLACK && w.lapse_w > w.fable_lapsed + 0.01;
        }
    }
    assert!(parted, "the slack world left no more week than Fable window at its renewals");
}
