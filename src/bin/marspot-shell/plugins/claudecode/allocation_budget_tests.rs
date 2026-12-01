//! A day's budget on real files: the droppable kinds stop at `SOFT`,
//! facts go on to `HARD`, one counter line per dropped kind is raised in
//! place, and a new process picks the counts up from the file.

use std::fs;
use std::path::PathBuf;

use super::*;
use crate::plugins::claudecode::allocation_events::{Event, EventLog, ymd};

const NOW: i64 = 1_795_530_644;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("marspot-budget-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    d
}

fn ev(at: i64, kind: &str, detail_len: usize) -> Event {
    Event { at, sid: 7, kind: kind.into(), profile: Some(3), class: "plain".into(), detail: "x".repeat(detail_len) }
}

fn day_len(d: &std::path::Path) -> u64 {
    fs::metadata(d.join(format!("{}.tsv", ymd(NOW)))).map_or(0, |m| m.len())
}

/// The bytes of a line of `kind` with a detail of `n` bytes.
fn line_len(agent: &str, kind: &str, n: usize) -> u64 {
    format!("{NOW}\t{agent}\t7\t{kind}\t3\tplain\t\n").len() as u64 + n as u64
}

fn counter_lines(d: &std::path::Path) -> Vec<String> {
    let text = fs::read_to_string(d.join(format!("{}.tsv", ymd(NOW)))).unwrap();
    text.lines().filter(|l| l.split('\t').nth(3) == Some(DROPPED)).map(str::to_string).collect()
}

#[test]
fn allocation_budget_drops_the_noisy_kind_keeps_facts_and_counts_once() {
    let d = dir("soft");
    let path = d.join(format!("{}.tsv", ymd(NOW)));
    let mut log = EventLog::new(d.clone());
    let big = 64 * 1024;
    while day_len(&d) + line_len("claude", "would_refuse_new", big) <= SOFT {
        assert!(log.append(&ev(NOW, "would_refuse_new", big)).unwrap());
    }
    let before = day_len(&d);
    assert!(!log.append(&ev(NOW, "would_refuse_new", big)).unwrap(), "past the soft budget a would_refuse_new is dropped");
    assert!(!log.append(&ev(NOW, "plan", big)).unwrap());
    assert!(log.append(&ev(NOW, "used", big)).unwrap(), "a fact is kept past the soft budget");
    assert!(log.append(&ev(NOW, "bound", 10)).unwrap());
    assert!(!log.append(&ev(NOW, "would_refuse_new", 10)).unwrap(), "a short line of a dropped kind stays out the rest of the day");
    let mut got = dropped_in(&path);
    got.sort();
    let (wm, wm_small) = (line_len("claude", "would_refuse_new", big), line_len("claude", "would_refuse_new", 10));
    assert_eq!(got, vec![("plan".to_string(), 1, line_len("claude", "plan", big)), ("would_refuse_new".to_string(), 2, wm + wm_small)]);
    assert_eq!(counter_lines(&d).len(), 2, "one counter line per dropped kind");
    let counters: u64 = counter_lines(&d).iter().map(|l| l.len() as u64 + 1).sum();
    let facts = line_len("claude", "used", big) + line_len("claude", "bound", 10);
    assert_eq!(day_len(&d) - before, counters + facts, "only the facts and the two counter lines were added");

    // a new process: the counts come back from the file and the same line is raised
    forget();
    let mut again = EventLog::new(d.clone());
    assert!(!again.append(&ev(NOW + 1, "would_refuse_new", 10)).unwrap());
    let got: Vec<_> = dropped_in(&path).into_iter().filter(|k| k.0 == "would_refuse_new").collect();
    assert_eq!(got, vec![("would_refuse_new".to_string(), 3, wm + 2 * wm_small)]);
    assert_eq!(counter_lines(&d).len(), 2, "no second counter line after the restart");

    // readers see the facts, never the counter lines
    let kinds: Vec<String> = again.read_since(NOW - 10, NOW + 10).into_iter().map(|e| e.kind).collect();
    assert!(kinds.iter().all(|k| k != DROPPED), "{kinds:?}");
    assert!(kinds.iter().any(|k| k == "used") && kinds.iter().any(|k| k == "bound"));
    fs::remove_dir_all(&d).unwrap();
}

/// The gate answers flip with a pane's state every turn and nothing
/// reads them back: past `SOFT` they stop, and the facts the readers
/// rebuild from go on.
#[test]
fn allocation_budget_drops_gate_rows_past_soft_and_keeps_moves() {
    let d = dir("gate");
    let mut log = EventLog::new(d.clone());
    let big = 64 * 1024;
    // moves are facts: they go on past the soft size
    while day_len(&d) <= SOFT {
        assert!(log.append(&ev(NOW, "moved", big)).unwrap());
    }
    assert!(!log.append(&ev(NOW, super::super::alloc_gate::KIND, 80)).unwrap(), "past the soft budget a gate row is dropped");
    assert!(log.append(&ev(NOW, "moved", 80)).unwrap(), "a move is still written");
    assert!(log.append(&ev(NOW, "rest", 80)).unwrap(), "a rest is still written");
    let got = dropped_in(&d.join(format!("{}.tsv", ymd(NOW))));
    assert_eq!(got, vec![("gate".to_string(), 1, line_len("claude", "gate", 80))]);
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn allocation_budget_hard_cap_drops_facts_too() {
    let d = dir("hard");
    let mut log = EventLog::for_agent(d.clone(), "codex");
    let big = 256 * 1024;
    let mut kept = 0;
    while log.append(&ev(NOW, "used", big)).unwrap() {
        kept += 1;
        assert!(kept <= 16, "the hard cap holds");
    }
    assert_eq!(kept, (HARD / line_len("codex", "used", big)) as usize);
    assert!(!log.append(&ev(NOW, "busy", big)).unwrap(), "past the hard cap every kind is dropped");
    assert!(!log.append(&ev(NOW, "used", 0)).unwrap(), "and stays dropped that day");
    let len = day_len(&d);
    assert!(len <= HARD + 2 * 128, "{len}");
    let path = d.join(format!("{}.tsv", ymd(NOW)));
    let mut got: Vec<String> = dropped_in(&path).into_iter().map(|k| k.0).collect();
    got.sort();
    assert_eq!(got, ["busy", "used"]);
    assert!(counter_lines(&d).iter().all(|l| l.starts_with("1795530644\tcodex\t0\tdropped\t-\t-\tkind=")));
    // the next day starts empty
    assert!(log.append(&ev(NOW + 86_400, "used", big)).unwrap());
    fs::remove_dir_all(&d).unwrap();
}
