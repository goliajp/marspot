//! The fleet the scheduler gates price and how a budget is held.

use marspot_agent::quota::{FIVE_FULL, FiveHour, Load, Quant};
use std::time::Duration;

pub fn accounts(n: u8) -> Vec<Quant> {
    (0..n).map(|i| Quant { id: i, r: 0.1 + 0.05 * f64::from(i), f: 0.3, t: 10.0 + 9.0 * f64::from(i), tf: 20.0 + 5.0 * f64::from(i), open: true, stale: false, window_unread: false, five: None }).collect()
}

/// Every fourth account behind a five-hour window renewing within
/// 5 h, from nearly spent to full.
pub fn five_hour(mut a: Vec<Quant>) -> Vec<Quant> {
    for (k, q) in a.iter_mut().step_by(4).enumerate() {
        let left = [0.001, 0.05, 0.15, FIVE_FULL][k];
        q.five = Some(FiveHour { left, renews_h: 0.7 + 1.2 * k as f64, full: FIVE_FULL });
    }
    a
}

pub fn loads(n: usize) -> Vec<Load> {
    (0..n).map(|i| Load { restricted: 0.002 * (i % 3) as f64, plain: 0.004 + 0.001 * (i % 5) as f64 }).collect()
}

/// `loads` with every fourth account, those `five_hour` puts behind a
/// window, drawing 0.07 an hour: 0.35 every five hours, past a full
/// window, so the window caps them at every renewal.
pub fn binding(mut l: Vec<Load>) -> Vec<Load> {
    for x in l.iter_mut().step_by(4) {
        *x = Load { restricted: 0.01, plain: 0.06 };
    }
    l
}

/// A wall-clock budget holds on the machines it was measured against,
/// which are macOS arm64 ones.  A hosted CI runner (`CI` set) is shared
/// and of unknown speed, and another platform is another machine: there
/// the time is printed and the work counts are still held.
pub fn within(what: &str, p: Duration, budget: Duration) {
    if std::env::var_os("CI").is_some() {
        println!("{what}: {p:?} against {budget:?} not held on a hosted CI runner");
        return;
    }
    if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        println!("{what}: {p:?} against {budget:?} not held off macOS arm64");
        return;
    }
    assert!(p < budget, "{what}: P95 {p:?} over {budget:?}");
}

pub fn p95(mut v: Vec<Duration>) -> Duration {
    v.sort();
    v[v.len() * 95 / 100]
}
