//! A day's budget on real files: each kind stops at its own share, the
//! others go on, nothing goes past `HARD`, one counter line per dropped
//! kind is raised in place, and a new process picks the bytes and the
//! counts up from the file.

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use super::*;
use crate::plugins::claudecode::allocation_events::{Event, EventLog, KEEP_DAYS, ymd};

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

/// Lines of `kind` of `n` bytes' detail appended until one is dropped;
/// how many were kept.
fn fill(log: &mut EventLog, kind: &str, n: usize) -> u64 {
    let mut kept = 0;
    while log.append(&ev(NOW, kind, n)).unwrap() {
        kept += 1;
    }
    kept
}

/// A kind past its share is dropped and counted, the rest of the day;
/// the other kinds go on; a new process rebuilds the bytes and counts.
#[test]
fn allocation_budget_drops_a_kind_past_its_share_and_keeps_the_others() {
    let d = dir("share");
    let path = d.join(format!("{}.tsv", ymd(NOW)));
    let mut log = EventLog::new(d.clone());
    let big = 4 * 1024;
    let kept = fill(&mut log, "would_refuse_new", big);
    assert_eq!(kept, OTHER / line_len("claude", "would_refuse_new", big), "a kind not named stops at `OTHER`");
    assert!(log.append(&ev(NOW, "used", big)).unwrap(), "another kind goes on");
    assert!(log.append(&ev(NOW, "bound", 10)).unwrap());
    // `bound` filled to within two lines of its share
    let b = line_len("claude", "bound", big);
    let mut bound = line_len("claude", "bound", 10);
    while bound + 2 * b <= share("bound") {
        assert!(log.append(&ev(NOW, "bound", big)).unwrap());
        bound += b;
    }
    assert!(!log.append(&ev(NOW, "would_refuse_new", 10)).unwrap(), "a short line of a dropped kind stays out the rest of the day");
    let (wr, wr_small) = (line_len("claude", "would_refuse_new", big), line_len("claude", "would_refuse_new", 10));
    assert_eq!(dropped_in(&path), vec![("would_refuse_new".to_string(), 2, wr + wr_small)]);
    assert_eq!(counter_lines(&d).len(), 1, "one counter line per dropped kind");

    // a new process: the counts come back from the file and the same line is raised
    forget();
    let mut again = EventLog::new(d.clone());
    assert!(!again.append(&ev(NOW + 1, "would_refuse_new", 10)).unwrap());
    assert_eq!(dropped_in(&path), vec![("would_refuse_new".to_string(), 3, wr + 2 * wr_small)]);
    assert_eq!(counter_lines(&d).len(), 1, "no second counter line after the restart");
    // and the bytes of a kind still under its share: `bound` takes one more line, not a new share
    assert_eq!(fill(&mut again, "bound", big), (share("bound") - bound) / b);
    assert!((share("bound") - bound) / b <= 1);

    // readers see the facts, never the counter lines
    let kinds: Vec<String> = again.read_since(NOW - 10, NOW + 10).into_iter().map(|e| e.kind).collect();
    assert!(kinds.iter().all(|k| k != DROPPED), "{kinds:?}");
    assert!(kinds.iter().any(|k| k == "used") && kinds.iter().any(|k| k == "bound"));
    fs::remove_dir_all(&d).unwrap();
}

/// A day already past a mebibyte of other kinds, as the busiest days
/// were, still takes its gate and plan rows: no kind is dropped for
/// what the others wrote.
#[test]
fn allocation_budget_keeps_gate_rows_on_a_big_day() {
    let d = dir("gate");
    let mut log = EventLog::new(d.clone());
    let big = 64 * 1024;
    fill(&mut log, "would_move", big);
    fill(&mut log, "used", big);
    assert!(day_len(&d) > 1 << 20, "{}", day_len(&d));
    assert!(log.append(&ev(NOW, super::super::alloc_gate::KIND, 80)).unwrap(), "a gate row is written");
    assert!(log.append(&ev(NOW, "plan", 80)).unwrap(), "a plan row is written");
    assert!(log.append(&ev(NOW, "moved", 80)).unwrap(), "a move is written");
    let mut got: Vec<String> = dropped_in(&d.join(format!("{}.tsv", ymd(NOW)))).into_iter().map(|k| k.0).collect();
    got.sort();
    assert_eq!(got, ["used", "would_move"], "only the kinds past their own share");
    fs::remove_dir_all(&d).unwrap();
}

/// The `session` lines that name a helper's session once it is known
/// have a share of their own, twice what a kind not named gets: a busy
/// helper day keeps them.
#[test]
fn allocation_budget_session_lines_have_their_own_share() {
    let d = dir("session");
    let mut log = EventLog::new(d.clone());
    // a session line's detail: `session=<uuid> cwd=<path>`
    let n = 100;
    let kept = fill(&mut log, "session", n);
    assert_eq!(share("session"), 32 << 10);
    assert_eq!(kept, share("session") / line_len("claude", "session", n), "{kept}");
    assert!(kept > OTHER / line_len("claude", "session", n), "{kept}");
    fs::remove_dir_all(&d).unwrap();
}

/// Codex's spend facts at the busiest day measured, 2026-12-07: about
/// 24200 lines of about 123 bytes beside 0.2 MiB of other kinds, every
/// one kept, far past what a kind not named may write.  Most of the day
/// is written straight to the file, as a shell that restarted in the
/// middle of the day finds it, so the restarted log rebuilds a spend
/// far past every share from the file: each append opens the file, and
/// 24200 appends passed the test's minute on a loaded runner.
#[test]
fn allocation_budget_keeps_every_spend_fact_of_the_busiest_day() {
    let d = dir("spend");
    let path = d.join(format!("{}.tsv", ymd(NOW)));
    let mut log = EventLog::for_agent(d.clone(), "codex");
    for _ in 0..50 {
        assert!(log.append(&ev(NOW, "used", 4000)).unwrap());
    }
    // `amount=4.689940 balance=45740.408865 in=159496 cached=158976 out=648 model=gpt-6.2-astra`
    let n = 88;
    let (lines, appended) = (24_200, 200);
    for i in 0..appended {
        assert!(log.append(&ev(NOW, "spend", n)).unwrap(), "spend line {i} dropped");
    }
    assert!(appended * line_len("codex", "spend", n) > OTHER, "past a kind not named in this process");
    let bulk = lines - 2 * appended;
    let line = format!("{NOW}\tcodex\t7\tspend\t3\tplain\t{}\n", "x".repeat(n));
    assert_eq!(line.len() as u64, line_len("codex", "spend", n));
    fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(line.repeat(bulk as usize).as_bytes()).unwrap();
    forget();
    let mut again = EventLog::for_agent(d.clone(), "codex");
    for i in 0..appended {
        assert!(again.append(&ev(NOW, "spend", n)).unwrap(), "spend line {i} after the restart dropped");
    }
    assert!(again.append(&ev(NOW, "wallet_drop", 40)).unwrap());
    assert!(lines * line_len("codex", "spend", n) > 2 << 20, "the day is the size measured");
    assert!(dropped_in(&path).is_empty(), "{:?}", dropped_in(&path));
    let text = fs::read_to_string(&path).unwrap();
    assert_eq!(text.lines().filter(|l| l.split('\t').nth(3) == Some("spend")).count() as u64, lines);
    assert!(day_len(&d) <= HARD);
    fs::remove_dir_all(&d).unwrap();
}

/// Another process's lines count to `HARD`: past it every kind is
/// dropped, and the day stays within it.
#[test]
fn allocation_budget_hard_cap_drops_facts_too() {
    let d = dir("hard");
    fs::create_dir_all(&d).unwrap();
    let path = d.join(format!("{}.tsv", ymd(NOW)));
    let other = HARD - 1000;
    let mut f = fs::File::create(&path).unwrap();
    f.write_all(format!("{NOW}\tcodex\t1\tused\t3\tplain\t{}\n", "y".repeat(other as usize - 40)).as_bytes()).unwrap();
    let mut log = EventLog::for_agent(d.clone(), "codex");
    assert!(log.append(&ev(NOW, "busy", 100)).unwrap());
    assert!(!log.append(&ev(NOW, "busy", 2000)).unwrap(), "past the hard cap every kind is dropped");
    assert!(!log.append(&ev(NOW, "used", 2000)).unwrap());
    assert!(!log.append(&ev(NOW, "used", 0)).unwrap(), "and stays dropped that day");
    let len = day_len(&d);
    assert!(len <= HARD + 2 * 128, "{len}");
    let mut got: Vec<String> = dropped_in(&path).into_iter().map(|k| k.0).collect();
    got.sort();
    assert_eq!(got, ["busy", "used"]);
    assert!(counter_lines(&d).iter().all(|l| l.starts_with("1795530644\tcodex\t0\tdropped\t-\t-\tkind=")));
    // the next day starts empty
    assert!(log.append(&ev(NOW + 86_400, "used", 64 * 1024)).unwrap());
    fs::remove_dir_all(&d).unwrap();
}

/// The bound on disk: every share and `OTHER_KINDS` kinds not named fit
/// in `HARD`, the most a day holds, and `KEEP_DAYS` days of it are what
/// one agent's directory holds at most.
#[test]
fn allocation_budget_shares_fit_the_day_and_the_disk_bound_is_stated() {
    let named: u64 = SHARES.iter().map(|s| s.1).sum();
    assert_eq!(HARD - (named + OTHER * OTHER_KINDS), 4 << 10, "the shares leave 4 KiB of a day: {named}");
    assert!(SHARES.iter().all(|s| s.1 > OTHER), "a named kind has more than one not named");
    assert!(SHARES.iter().all(|s| !FACTS.contains(&s.0)), "a fact has no share");
    assert_eq!(KEEP_DAYS as u64 * HARD, 60 << 20, "the directory's bound");
}
