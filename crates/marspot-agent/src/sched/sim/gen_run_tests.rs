//! Generated worlds run end to end: a made-up trace fitted, a world drawn
//! from the fit as trace lines, read back and run.

use super::r#gen::line::Out;
use super::r#gen::{Fit, fit};
use super::world::world;
use super::*;

/// Monday 2026-11-30 00:00 in Japan (UTC+9).
const MON: i64 = 1_795_964_400;
const H: i64 = 3600;

/// Two accounts a quarter left, four panes busy a minute in five at
/// three points a busy hour, the even ones half on Fable; someone is at the
/// first pane.
pub fn made_up(hours: i64) -> String {
    let mut l: Vec<(i64, String)> = Vec::new();
    for (a, r) in [("P1", MON + 30 * H), ("P2", MON + 60 * H)] {
        l.push(Out::new(MON, "acct").kv("agent", "alpha").kv("acct", a).kv("week_renews", r).kv("fable_renews", r).done());
        l.push(Out::new(MON, "read").kv("agent", "alpha").kv("sid", 0).kv("acct", a).kv("week", 0.25).kv("fable", 0.5).kv("week_renews", r).kv("fable_renews", r).done());
    }
    for k in 0..4u64 {
        let base = |at: i64, kind: &str| Out::new(at, kind).kv("agent", "alpha").kv("sid", 100 + k);
        l.push(base(MON, "pane").kv("acct", "P1").kv("class", if k % 2 == 0 { "fable" } else { "plain" }).kv("proj", "proj-01").done());
        let mut t = MON + 240;
        while t + 60 < MON + hours * H {
            l.push(base(t, "turn").kv("state", "busy").done());
            l.push(base(t + 60, "turn").kv("state", "rest").done());
            let fable = if k % 2 == 0 { 0.025 } else { 0.0 };
            l.push(base(t, "use").kv("class", "fable").kv("pts", fable).done());
            l.push(base(t, "use").kv("class", "other").kv("pts", 0.05 - fable).done());
            t += 300;
        }
        l.push(base(MON + 600, "boundary").kv("user", u8::from(k == 0)).done());
    }
    marspot_sort::by_key(&mut l, |x| x.0);
    l.into_iter().map(|x| x.1).collect()
}

pub fn made_up_fit() -> Fit {
    fit(&made_up(72)).expect("a fit")
}

fn go(name: &str, policy: Kind, days: i64) -> Outcome {
    let w = world(name).expect("a world");
    let mut s = script(w, Some(&made_up_fit()), 1, (days as u32).div_ceil(7)).expect("a script");
    s.end = s.end.min(days * 24 * H);
    let mut c = Config::of_world(&s, policy, w, 1);
    c.warmup = 0;
    run(&c)
}

#[test]
fn sched_sim_a_generated_world_reads_back_as_a_script() {
    let w = world("base").unwrap();
    let s = script(w, Some(&made_up_fit()), 1, 1).unwrap();
    assert_eq!(s.windowed.iter().map(|a| a.id).collect::<Vec<_>>(), vec![1, 2]);
    assert!(s.panes.len() >= 4);
    // generated pane lines name no account: a run places each at birth
    assert!(s.panes.iter().all(|p| p.on == 0));
    assert!(s.panes.iter().any(|p| p.turns.iter().any(|t| t.attended)), "attend lines reach the turns");
    assert!(script(w, None, 1, 1).is_err(), "a generated world needs a fit");
    assert!(!script(world("old").unwrap(), None, 1, 1).unwrap().panes.is_empty());
}

#[test]
fn sched_sim_a_lost_account_serves_nothing_after_its_loss() {
    let base = go("base", Kind::Today, 7);
    let loss = go("loss", Kind::Today, 7);
    assert!(loss.sum.unmet > base.sum.unmet + 0.5, "base {:?} loss {:?}", base.sum, loss.sum);
}

#[test]
fn sched_sim_a_biased_view_changes_what_the_policy_decides() {
    let base = go("base", Kind::Today, 4);
    let bias = go("bias*3", Kind::Today, 4);
    assert_eq!(base.weeks.len(), bias.weeks.len());
    assert_ne!(base.digest, bias.digest);
}

#[test]
fn sched_sim_a_generated_world_is_granted_resets_at_the_traces_rate() {
    use super::r#gen::resets::draw;
    use super::script::ResetKind;
    let end = 40 * 24 * H;
    let r = draw([1.0, 0.5], "base", 1, end);
    assert_eq!(r, draw([1.0, 0.5], "base", 1, end), "the same arguments give the same grants");
    let n = |k: ResetKind| r.iter().filter(|x| x.kind == k).count();
    assert!((25..=55).contains(&n(ResetKind::Full)), "{}", n(ResetKind::Full));
    assert!((8..=35).contains(&n(ResetKind::Window)), "{}", n(ResetKind::Window));
    assert!(r.windows(2).all(|w| w[0].at <= w[1].at) && r.iter().all(|x| x.acct == 0 && x.at < end));
    assert!(draw([0.0; 2], "base", 1, end).is_empty());
    assert_eq!(made_up_fit().resets, [0.0; 2], "a trace with no reset in its readings grants none");
}
