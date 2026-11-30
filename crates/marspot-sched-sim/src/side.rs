//! The other facts the app keeps, as trace lines: usage-feed samples,
//! reset readings and claims, Codex credit lots, and helper lifetimes.
//! A helper's task, a claim's reason and a reset's raw block are text
//! and are left out.

use std::path::Path;

use crate::words::{Line, Trace};

/// Rows of a tab-separated file with a header, as (header, row) pairs.
fn rows(path: &Path, mut each: impl FnMut(&[&str], &[&str])) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    let mut lines = text.lines();
    let Some(head) = lines.next() else { return };
    let head: Vec<&str> = head.split('\t').collect();
    for l in lines {
        each(&head, &l.split('\t').collect::<Vec<_>>());
    }
}

fn field<'a>(head: &[&str], row: &[&'a str], name: &str) -> &'a str {
    head.iter().position(|h| *h == name).and_then(|i| row.get(i).copied()).unwrap_or("")
}

fn at(s: &str) -> Option<i64> {
    s.parse().ok()
}

/// `usage/usage_samples/<day>.tsv`.
pub fn samples(path: &Path, trace: &mut Trace) {
    rows(path, |h, r| {
        let Some(t) = at(field(h, r, "collected_at")) else { return };
        let l = Line::new(t, "read").kv("src", "feed").kv("agent", field(h, r, "agent")).kv("acct", format!("P{}", field(h, r, "profile")));
        trace.add(l.kv("window", crate::words::ratio(field(h, r, "window"))).kv("used", field(h, r, "used")).kv("limit", field(h, r, "limit_or_pct")).kv("resets_at", field(h, r, "resets_at")));
    });
}

/// `usage/resets/<day>.tsv`: what was read of each account's resets.
pub fn resets(path: &Path, trace: &mut Trace) {
    rows(path, |h, r| {
        let Some(t) = at(field(h, r, "observed_at")) else { return };
        let l = Line::new(t, "reset").kv("agent", field(h, r, "agent")).kv("acct", format!("P{}", field(h, r, "profile")));
        trace.add(l.kv("source", field(h, r, "source")).kv("outcome", field(h, r, "outcome")));
    });
}

/// `usage/reset_claims/<day>.tsv`.
pub fn claims(path: &Path, trace: &mut Trace) {
    rows(path, |h, r| {
        let Some(t) = at(field(h, r, "at")) else { return };
        let l = Line::new(t, "reset").kv("claim", "1").kv("agent", field(h, r, "provider")).kv("acct", format!("P{}", field(h, r, "profile")));
        trace.add(l.kv("kind", field(h, r, "kind")).kv("result", field(h, r, "result")).kv("left_after", field(h, r, "left_after")));
    });
}

/// `plugins/codex/credit_lots.tsv`: `profile at amount expires state`,
/// no header.
pub fn lots(path: &Path, trace: &mut Trace) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    for f in text.lines().map(|l| l.split('\t').collect::<Vec<_>>()) {
        let (Some(p), Some(t)) = (f.first(), f.get(1).and_then(|s| at(s))) else { continue };
        let l = Line::new(t, "lot").kv("agent", "codex").kv("acct", format!("P{p}"));
        trace.add(l.kv("amount", f.get(2).copied().unwrap_or("")).kv("expires", f.get(3).copied().unwrap_or("")));
    }
}

/// `helpers/events.log` lines: `ms ms id event k=v…`.  Only starts, ends
/// and ended turns, and of a start only who and on what.
pub fn helpers(path: &Path, from: i64, trace: &mut Trace) {
    let Ok(text) = std::fs::read_to_string(path) else { return };
    for f in text.lines().map(|l| l.split('\t').collect::<Vec<_>>()) {
        let (Some(ms), Some(id), Some(ev)) = (f.first().and_then(|s| at(s)), f.get(2), f.get(3)) else { continue };
        let t = ms / 1000;
        if t < from || !matches!(*ev, "started" | "stopped" | "turn_ended") {
            continue;
        }
        let mut l = Line::new(t, "helper").kv("id", id).kv("state", ev);
        if *ev == "started" {
            let kv = |k: &str| f.iter().find_map(|w| w.strip_prefix(k)?.strip_prefix('=')).unwrap_or("");
            for k in ["parent", "agent", "account", "model", "mode", "isolation", "budget"] {
                l = l.kv(k, kv(k));
            }
        }
        trace.add(l);
    }
}
