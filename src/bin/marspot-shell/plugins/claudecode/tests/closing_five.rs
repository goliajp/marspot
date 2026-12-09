//! Panes working on an account whose five hours fill within minutes
//! leave before the window shuts, the slowest too; working panes on an
//! account that is only short wait for rest as before.

use super::*;

/// One account with a five-hour window at `five`, renewing in three
/// hours, its week at 0.9.
fn account(mail: &str, five: Option<f64>, at: i64) -> String {
    let five_s = five.map_or("null".to_string(), |f| f.to_string());
    let reset_5h = five.map_or("null".to_string(), |_| (at + 3 * 3600).to_string());
    let u7 = if five.is_some() { 0.9 } else { 0.2 };
    format!(
        r#"{{"name":"{mail}","email":"{mail}","status":"allowed","utilization_5h":{five_s},
            "utilization_7d":{u7},"reset_5h":{reset_5h},"reset_7d":4102444800,"tier":"default_claude_max_20x",
            "collected_at":"{}","model_limits":[{{"label":"Fable","utilization":0.1,"reset":4102444800}}]}}"#,
        crate::plugins::usage::iso_utc(at)
    )
}

/// An hour of readings: P1's five hours rising `per_hour` to where the
/// feed has them now, its week rising a ninth of that.
fn five_rising(result: &mut ScanResult, mail: &str, per_hour: f64) {
    let now = rooms::unix_now();
    let feed = marspot::cc_usage::read().expect("the feed");
    let mut cache = super::burn::TrendCache::default();
    let mut log = Vec::new();
    for k in (1..=12i64).rev() {
        let at = now - k * 300;
        let accounts: Vec<CcAccount> = feed
            .accounts
            .iter()
            .filter(|a| a.email == mail)
            .map(|a| {
                let fable = vec![CcModelLimit { label: "Fable".into(), util: Some(0.1), reset: a.reset_7d, span_secs: Some(604_800) }];
                CcAccount { util_5h: a.util_5h.map(|u| u - per_hour * k as f64 / 12.0), util_7d: a.util_7d.map(|u| u - per_hour / 9.0 * k as f64 / 12.0), collected_at: at, model_limits: fable, ..a.clone() }
            })
            .collect();
        cache.take(Some(&CcUsage { generated_at: at, accounts }), at, &mut log);
    }
    result.speeds = cache.take(Some(&feed), now, &mut log);
}

fn run(tag: &str, five: f64) -> Vec<u64> {
    run_sweeps(tag, five, 1)
}

fn run_sweeps(tag: &str, five: f64, sweeps: usize) -> Vec<u64> {
    rebalance_mode(marspot::settings::Rebalance::DryRun);
    let home = quota_home(tag);
    let now = rooms::unix_now();
    write_feed(&home, &[account(&format!("{tag}1@example"), Some(five), now), account(&format!("{tag}2@example"), None, now)]);
    let host = FakeHost::new(home.join("state"));
    let (mut plugin, mut result) = panes_on(&home, tag, &host, 1, &[(301, 900.0, true), (302, 100.0, true), (303, 500.0, true)]);
    // the runner's own load is not this test's machine
    plugin.host_load = || None;
    for sid in [301, 302, 303] {
        result.new_vetoes.insert(sid, (true, true));
        confirmed(&format!("u-{tag}-{sid}"));
    }
    five_rising(&mut result, &format!("{tag}1@example"), 0.36);
    for _ in 0..sweeps {
        sweep(&mut plugin, &host, &mut result);
    }
    moved(&host)
}

/// 0.04 left at 0.36 an hour is under seven minutes: every working
/// pane leaves before the window shuts, work in flight and timers
/// notwithstanding, one a pass so the restarts do not pile up.
#[test]
fn closing_five_hours_working_panes_leave_before_the_window_shuts() {
    assert_eq!(run("cf", 0.94), vec![301]);
    assert_eq!(run_sweeps("cf3", 0.94, 3), vec![301, 302, 303]);
}

/// The lead a closing account is judged by counts a feed pass: the one
/// the usage plugin runs.
#[test]
fn closing_five_hours_lead_counts_the_feed_s_own_pass() {
    assert_eq!(marspot_agent::sched::drive::closing::READ_EVERY_S, crate::plugins::usage::PASS_EVERY.as_secs() as i64);
}

/// 0.19 left is over half an hour: short, and the working panes wait.
#[test]
fn closing_five_hours_short_but_not_closing_working_panes_wait() {
    assert_eq!(run("cfw", 0.79), Vec::<u64>::new());
}
