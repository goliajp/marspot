//! The fit and the generator on made-up traces built here.

use super::fit::Usage;
use super::line::{Out, Rec, records};
use super::panes::{busy_hours, panes};
use super::rng::Stream;
use super::sample::{Empirical, HOURS_OF_WEEK, Rates, hour_of_week};
use super::*;
use crate::sched::sim::world::{WORLDS, world};

/// Monday 2026-11-30 00:00 in Japan (UTC+9).
const MON: i64 = 1_795_964_400;
const H: i64 = 3600;

/// A made-up trace: two accounts, `n` panes of `proj-01` open from the
/// start and `born` born later, each turning busy for 60 s every 300 s
/// and spending a point an hour, half on Fable for the even panes; the
/// first pane has someone at it every hour and compacts twice; one helper.
fn trace(n: u64, born: u64, hours: i64) -> String {
    let mut l: Vec<(i64, String)> = Vec::new();
    let mut add = |o: Out| l.push(o.done());
    for (a, r) in [("P1", MON + 50 * H), ("P2", MON + 100 * H)] {
        add(Out::new(MON, "acct").kv("agent", "alpha").kv("acct", a).kv("week_renews", r).kv("fable_renews", r));
        add(Out::new(MON, "read").kv("agent", "alpha").kv("sid", 0).kv("acct", a).kv("week", 0.25).kv("fable", 0.5).kv("week_renews", r).kv("fable_renews", r));
    }
    let end = MON + hours * H;
    let last = n + born;
    for k in 0..last {
        let born = if k < n { MON } else { MON + (10 + 7 * k as i64) * H };
        // with no later panes, the panes open at the start stay open
        let death = if k + 1 == last || last == n { end } else { born + 20 * H };
        let base = |at: i64, kind: &str| Out::new(at, kind).kv("agent", "alpha").kv("sid", 100 + k);
        add(base(born, "pane").kv("acct", "P1").kv("class", if k % 2 == 0 { "fable" } else { "plain" }).kv("proj", "proj-01"));
        let mut t = born + 240;
        while t + 60 < death.min(end) {
            add(base(t, "turn").kv("state", "busy"));
            add(base(t + 60, "turn").kv("state", "rest"));
            let fable = if k % 2 == 0 { 1.0 / 24.0 } else { 0.0 };
            add(base(t, "use").kv("class", "fable").kv("pts", fable));
            add(base(t, "use").kv("class", "other").kv("pts", 1.0 / 12.0 - fable));
            t += 300;
        }
        if death < end {
            add(base(death, "pane").kv("end", 1));
        }
        add(base(born + 600, "boundary").kv("user", u8::from(k == 0)));
    }
    for (at, before, after) in [(MON + 2 * H, 1000, 100), (MON + 4 * H, 1300, 200)] {
        l.push(Out::new(at, "compacted").kv("agent", "alpha").kv("sid", 100).kv("before", before).kv("after", after).done());
    }
    l.push(Out::new(MON + H, "helper").kv("id", 900).kv("state", "started").kv("parent", 100).kv("agent", "beta").kv("model", "m1").done());
    l.push(Out::new(MON + H + 120, "helper").kv("id", 900).kv("state", "stopped").done());
    marspot_sort::by_key(&mut l, |x| x.0);
    l.into_iter().map(|x| x.1).collect()
}

#[test]
fn sim_lines_read_back_what_was_written() {
    let (at, text) = Out::new(42, "use").kv("agent", "alpha").kv("pts", "0.5000").done();
    let r = Rec::parse(&text).unwrap();
    assert_eq!((at, r.at, r.kind, r.get("agent"), r.num("pts")), (42, 42, "use", Some("alpha"), Some(0.5)));
    assert!(Rec::parse("x\tuse\t").is_none());
}

#[test]
fn sim_hour_of_week_starts_monday_midnight_in_japan() {
    assert_eq!(hour_of_week(MON), 0);
    assert_eq!(hour_of_week(MON - 1), 167);
    assert_eq!(hour_of_week(MON + 30 * H + 59), 30);
}

#[test]
fn sim_thin_cells_take_their_day_part_by_hours_watched() {
    let (mut ev, mut w) = ([0.0; HOURS_OF_WEEK], [0.0; HOURS_OF_WEEK]);
    // hour 1 watched three weeks keeps its own rate; hours 6..12 of
    // Monday watched once each share their day part's
    w[1] = 3.0;
    ev[1] = 6.0;
    for x in &mut w[6..12] {
        *x = 1.0;
    }
    ev[7] = 3.0;
    let r = Rates::fit(&ev, &w);
    assert_eq!(r.0[1], 2.0);
    // Monday 06-12 watched 6 hours < 18: the week's 06-12 day part
    assert_eq!(r.0[6], 0.5);
    assert_eq!(r.0[7], 0.5);
    assert_eq!(r.0[24 + 7], 0.5);
    // a day part never watched: every hour watched
    assert_eq!(r.0[20], 9.0 / 9.0);
}

#[test]
fn sim_use_without_a_turn_goes_to_the_busy_hour_before() {
    let text = trace(1, 3, 48);
    let recs = records(&text);
    let mut p = panes(&recs).remove(&("alpha".into(), "100".into())).unwrap();
    let total: f64 = p.used.values().map(|u| u[0] + u[1]).sum();
    let hour = p.busy.keys().copied().last().unwrap();
    p.used.insert(hour + 5 * H, [0.0, 1.0, 0.0]);
    let hours = busy_hours(&p);
    assert_eq!(hours.len(), p.busy.len());
    let sum: f64 = hours.iter().map(|h| h[0] + h[1]).sum();
    assert!((sum - total - 1.0).abs() < 1e-9);
}

#[test]
fn sim_an_empty_project_is_unknown_and_keeps_the_known_one() {
    let line = |at: i64, sid: u64, proj: &str| Out::new(at, "pane").kv("agent", "alpha").kv("sid", sid).kv("proj", proj).done().1;
    let text = [line(MON, 1, "proj-01"), line(MON + 60, 1, ""), line(MON, 2, "")].concat();
    let recs = records(&text);
    let ps = panes(&recs);
    assert_eq!(ps[&("alpha".to_string(), "1".to_string())].proj.as_deref(), Some("proj-01"));
    assert_eq!(ps[&("alpha".to_string(), "2".to_string())].proj, None);
}

#[test]
fn sim_fit_reads_panes_turns_use_attendance_helpers_and_accounts() {
    let fit = fit(&trace(2, 3, 72)).unwrap();
    assert_eq!(fit.groups.len(), 1);
    let g = &fit.groups[0];
    assert_eq!((g.agent.as_str(), g.proj.as_str(), g.initial_left.len()), ("alpha", "proj-01", 2));
    assert_eq!(g.initial_left, vec![Some(20.0 * H as f64); 2]);
    // four of five lives end at 20 h; the last pane is open at the end
    assert_eq!((g.lives.seen(), g.lives.ended()), (5, 4));
    let steps = g.lives.steps();
    assert!(steps.len() == 1 && steps[0].0 == 20.0 * H as f64 && (steps[0].1 - 0.2).abs() < 1e-12, "{steps:?}");
    assert_eq!((g.turns.quantile(0.5), g.rests.quantile(0.5)), (Some(60.0), Some(240.0)));
    let Usage::Points { rate, phi, fable_panes } = &g.usage else { panic!("alpha panes have points") };
    assert_eq!((phi[0].values(), phi[1].values(), *fable_panes), (&[0.5, 0.5, 0.5][..], &[0.0, 0.0][..], Some(0.6)));
    assert!((rate[0].quantile(0.5).unwrap() - 1.0).abs() < 1e-6);
    assert!(!fit.attend_lines);
    assert!(g.attend.iter().any(|a| *a > 0.0));
    assert_eq!((g.compact_before.len(), g.ctx_growth.len()), (2, 1));
    assert_eq!(g.helper_models, vec![("beta".to_string(), "m1".to_string())]);
    assert_eq!(g.helper_lives.values(), &[120.0]);
    assert_eq!(fit.accounts.len(), 2);
    assert_eq!((fit.accounts[1].week, fit.accounts[1].fable), (Some(0.25), Some(0.5)));
    assert_eq!(fit.growth, 0.0);
}

#[test]
fn sim_generate_is_the_same_for_the_same_world_and_seed() {
    let fit = fit(&trace(2, 3, 72)).unwrap();
    let base = world("base").unwrap();
    let a = generate(&fit, base, 7, 2);
    assert!(a.len() > 100);
    assert_eq!(a, generate(&fit, base, 7, 2));
    assert_ne!(a, generate(&fit, base, 8, 2));
    assert!(a.windows(2).all(|w| w[0].0 <= w[1].0));
    assert_eq!(Stream::new("base", 1, "x").uniform(), Stream::new("base", 1, "x").uniform());
    assert_ne!(Stream::new("base", 1, "x").uniform(), Stream::new("short", 1, "x").uniform());
}

#[test]
fn sim_attendance_draws_move_no_other_line_and_growth_compounds_weekly() {
    let fit1 = fit(&trace(2, 3, 72)).unwrap();
    let base = world("base").unwrap();
    let mut fit2 = fit1.clone();
    fit2.groups[0].attend = [1.0; 24];
    let not_attend = |f: &Fit| generate(f, base, 5, 2).into_iter().filter(|l| !l.1.contains("\tattend\t")).collect::<Vec<_>>();
    assert_eq!(not_attend(&fit1), not_attend(&fit2));
    let mut grown = fit1.clone();
    grown.growth = 0.5;
    let week_pts = |f: &Fit, w: i64| {
        let text: String = generate(f, base, 5, 2).into_iter().map(|l| l.1).collect();
        let lo = f.start + w * 7 * 24 * H;
        records(&text).iter().filter(|r| r.kind == "use" && r.at >= lo && r.at < lo + 7 * 24 * H).map(|r| r.num("pts").unwrap()).sum::<f64>()
    };
    assert!((week_pts(&grown, 0) - week_pts(&fit1, 0)).abs() < 1e-3);
    assert!((week_pts(&grown, 1) - 1.5 * week_pts(&fit1, 1)).abs() < 1e-2 * week_pts(&fit1, 1));
}

#[test]
fn sim_generated_lines_are_a_trace_the_fit_reads() {
    let fit1 = fit(&trace(2, 3, 72)).unwrap();
    let text: String = generate(&fit1, world("base").unwrap(), 1, 3).into_iter().map(|l| l.1).collect();
    let fit2 = fit(&text).unwrap();
    assert_eq!(fit2.accounts.len(), 2);
    assert_eq!(fit2.groups[0].turns.quantile(0.5), Some(60.0));
    assert_eq!(fit2.groups[0].rests.quantile(0.5), Some(240.0));
    let renews = records(&text).iter().filter(|r| r.kind == "renew" && r.get("acct") == Some("P1") && r.get("kind") == Some("week")).map(|r| r.at).collect::<Vec<_>>();
    assert_eq!(renews, vec![MON + 50 * H, MON + 50 * H + 7 * 24 * H, MON + 50 * H + 14 * 24 * H]);
}

#[test]
fn sim_worlds_change_what_they_say() {
    let fit = fit(&trace(2, 3, 72)).unwrap();
    let lines = |w: &str| generate(&fit, world(w).unwrap(), 3, 2).into_iter().map(|l| l.1).collect::<String>();
    let pure = lines("pure");
    assert!(records(&pure).iter().filter(|r| r.kind == "use").all(|r| r.get("class") == Some("fable")));
    assert!(lines("old").is_empty());
    let newproj = lines("newproj");
    let new: Vec<i64> = records(&newproj).iter().filter(|r| r.kind == "pane" && r.get("proj") == Some("new")).map(|r| r.at).collect();
    assert!(!new.is_empty() && new.iter().all(|t| *t >= MON + 2 * 24 * H));
    // points per busy turn: the number of panes is drawn per world
    let pts = |text: &str| {
        let recs = records(text);
        let busy = recs.iter().filter(|r| r.kind == "turn" && r.get("state") == Some("busy")).count();
        recs.iter().filter(|r| r.kind == "use").filter_map(|r| r.num("pts")).sum::<f64>() / busy as f64
    };
    let (base, short, slack) = (pts(&lines("base")), pts(&lines("short")), pts(&lines("slack")));
    assert!(short > base * 1.2 && slack < base * 0.8, "{short} {base} {slack}");
    assert_eq!(WORLDS.len(), 10);
    // twins: the two accounts start alike and renew together
    let (twins, base_lines) = (lines("twins"), lines("base"));
    let start: Vec<(&str, &str, &str)> = records(&twins).iter().filter(|r| r.kind == "read").map(|r| (r.get("week").unwrap(), r.get("fable").unwrap(), r.get("week_renews").unwrap())).collect();
    assert!(start.len() == 2 && start[0] == start[1], "{start:?}");
    let base: Vec<(&str, &str, &str)> = records(&base_lines).iter().filter(|r| r.kind == "read").map(|r| (r.get("week").unwrap(), r.get("fable").unwrap(), r.get("week_renews").unwrap())).collect();
    assert!(base.len() == 2 && base[0] != base[1], "{base:?}");
    assert_eq!((world("bias*3").unwrap().view.bias, world("bias/3").unwrap().view.bias), (3.0, 1.0 / 3.0));
}

#[test]
fn sim_loss_draws_its_day_and_distinct_accounts() {
    let loss = world("loss").unwrap().loss.unwrap();
    let accts: Vec<String> = (1..=8).map(|k| format!("P{k}")).collect();
    let (at, lost) = loss.draw("loss", 5, MON, &accts);
    assert_eq!((at, lost.clone()), loss.draw("loss", 5, MON, &accts));
    assert!((MON + 2 * 24 * H..MON + 3 * 24 * H).contains(&at));
    assert_eq!(lost.len(), 2);
    assert_ne!(lost[0], lost[1]);
}

#[test]
fn sim_check_passes_on_its_own_trace_and_fails_on_a_doubled_one() {
    let text = trace(4, 0, 96);
    let fit1 = fit(&text).unwrap();
    let rows = check(&text, &fit1, world("base").unwrap(), 20);
    assert!(rows.iter().all(|r| r.pass), "{}", table(&rows));
    let mut fit2 = fit1.clone();
    if let Usage::Points { rate, .. } = &mut fit2.groups[0].usage {
        *rate = [0, 1].map(|k| Empirical::new(rate[k].values().iter().map(|v| v * 2.0).collect()));
    }
    let rows = check(&text, &fit2, world("base").unwrap(), 5);
    assert!(rows.iter().any(|r| r.what == "fleet_pts_per_hour" && !r.pass));
    assert!(table(&rows).ends_with("FAIL\n"));
}

#[test]
fn sim_check_allows_a_duration_two_seconds_and_fleet_points_only_their_share() {
    use super::check::allowed;
    assert_eq!(allowed("turn_s", 8.0), 2.0);
    assert_eq!(allowed("rest_s", 100.0), 15.0);
    assert_eq!(allowed("fleet_pts_per_hour", 8.0), 8.0 * 0.15);
    assert_eq!(allowed("fleet_pts_per_hour", 0.0), 0.0);
}
