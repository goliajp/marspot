//! `boundary`, `compacted` and `reading` rows, each written once per
//! change, and every rest that lasts `BOUNDARY_GAP` with its row.

use marspot_term::id_hash::IdMap;
use std::fs;
use std::io::Write as _;
use std::path::PathBuf;

use super::*;
use crate::plugins::allocation::Class;
use crate::plugins::claudecode::allocation_inputs::PaneIn;

const NOW: i64 = 1_795_716_000;

fn root(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("marspot-more-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn account(profile: u8, week: f64, measured_at: i64) -> AccountIn {
    AccountIn { profile, week_used: week, fable_used: None, fable_known: true, week_renews: NOW + 3600, fable_renews: NOW + 3600, open: true, measured_at, supply: Vec::new(), five: None }
}

fn pane(sid: u64, resting: bool, transcript: &Path) -> PaneIn {
    PaneIn { sid, profile: 3, number: 3, class: Class::Plain, marked_at: None, refused_at: None, resting, helper: false, out: false, transcript: Some(transcript.to_path_buf()), session: None, cwd: None }
}

fn snap(now: i64, panes: Vec<PaneIn>, accounts: Vec<AccountIn>) -> Snapshot {
    let live = panes.iter().map(|p| p.sid).collect();
    Snapshot { now, feed_at: Some(now), accounts, panes, live, refused_five: Vec::new() }
}

/// The rows of `kind` written so far: (at, detail).
fn rows(a: &Allocation, kind: &str) -> Vec<(i64, String)> {
    a.events.read_since(NOW - 10, NOW + 86_400).into_iter().filter(|e| e.kind == kind).map(|e| (e.at, e.detail)).collect()
}

/// Pane 481 rests, works 10 s and rests again: the second turn end is
/// inside the gap and gets its row once the gap is over, while it rests.
#[test]
fn allocation_boundary_one_row_per_turn_end_at_most_one_per_gap_and_none_lost() {
    let d = root("boundary");
    let t = d.join("s.jsonl");
    fs::write(&t, "").unwrap();
    let mut a = Allocation::new(d.join("alloc_events"));
    let holds: IdMap<u64, Hold> = [(481, Hold { child: Some(true), timer: Some(false), focus: true, claude_pid: 7, ..Hold::default() })].into_iter().collect();
    let step = |a: &mut Allocation, at: i64, resting: bool| {
        a.record_more(&snap(at, vec![pane(481, resting, &t)], Vec::new()), &holds);
    };
    step(&mut a, NOW, false);
    step(&mut a, NOW + 2, true);
    step(&mut a, NOW + 4, true);
    step(&mut a, NOW + 10, false);
    step(&mut a, NOW + 20, true);
    assert_eq!(rows(&a, "boundary").len(), 1, "the second turn end is inside the gap");
    step(&mut a, NOW + 32, true);
    let got = rows(&a, "boundary");
    assert_eq!(got.iter().map(|r| r.0).collect::<Vec<_>>(), [NOW + 2, NOW + 32]);
    assert_eq!(got[0].1, "holds=child,focus tasks=0 oldest_s=- helpers=0 child=1 timer=0 user=0 focus=1 tokens=- shells=0 agents=0 agent_tokens=-");
    // a turn end inside the gap whose rest is over by then has no row
    step(&mut a, NOW + 40, false);
    step(&mut a, NOW + 41, true);
    step(&mut a, NOW + 45, false);
    step(&mut a, NOW + 80, false);
    assert_eq!(rows(&a, "boundary").len(), 2);
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn allocation_boundary_names_live_tasks_and_a_person_writing_and_a_compaction_is_a_row() {
    let d = root("tasks");
    let t = d.join("s.jsonl");
    let at = |s: i64| {
        let secs = NOW + s;
        let (h, m, sec) = ((secs % 86_400) / 3600, (secs % 3600) / 60, secs % 60);
        format!("2026-11-26T{h:02}:{m:02}:{sec:02}.000Z")
    };
    let mut f = fs::File::create(&t).unwrap();
    writeln!(f, r#"{{"type":"user","timestamp":"{}","message":{{"content":"keep going"}}}}"#, at(-100)).unwrap();
    writeln!(f, r#"{{"type":"user","timestamp":"{}","message":{{"content":[{{"type":"tool_result","content":"ok"}}]}},"toolUseResult":{{"isAsync":true,"agentId":"a1"}}}}"#, at(-90)).unwrap();
    // the subagent's own transcript: its context at its last reply
    let sub = d.join("s").join("subagents");
    fs::create_dir_all(&sub).unwrap();
    let reply = |s: i64, n: u64| format!(r#"{{"type":"assistant","timestamp":"{}","message":{{"usage":{{"input_tokens":{n},"output_tokens":5}}}}}}"#, at(s));
    fs::write(sub.join("agent-a1.jsonl"), format!("{}\n{}\n", reply(-80, 1000), reply(-70, 31_000))).unwrap();
    let mut a = Allocation::new(d.join("alloc_events"));
    let holds: IdMap<u64, Hold> = [(441, Hold { child: Some(false), timer: Some(false), claude_pid: 9, ..Hold::default() })].into_iter().collect();
    a.record_more(&snap(NOW, vec![pane(441, true, &t)], Vec::new()), &holds);
    let got = rows(&a, "boundary");
    assert_eq!(got[0].1, "holds=tasks,user tasks=1 oldest_s=90 helpers=0 child=0 timer=0 user=1 focus=0 tokens=- shells=0 agents=1 agent_tokens=31005");
    writeln!(f, r#"{{"type":"system","subtype":"compact_boundary","timestamp":"{}","compactMetadata":{{"trigger":"manual","preTokens":257614}}}}"#, at(5)).unwrap();
    writeln!(f, r#"{{"type":"assistant","timestamp":"{}","message":{{"usage":{{"input_tokens":3,"cache_read_input_tokens":40000,"output_tokens":7}}}}}}"#, at(8)).unwrap();
    a.record_more(&snap(NOW + 10, vec![pane(441, true, &t)], Vec::new()), &holds);
    assert_eq!(rows(&a, "compacted"), [(NOW + 10, format!("before=257614 after=40010 trigger=manual at={}", NOW + 5))]);
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn allocation_reading_written_when_it_changes_not_when_only_polled_again_and_known_after_a_restart() {
    let d = root("reading");
    let events = d.join("alloc_events");
    let mut a = Allocation::new(events.clone());
    let none = IdMap::default();
    a.record_more(&snap(NOW, Vec::new(), vec![account(3, 0.94, NOW), account(5, 0.09, NOW)]), &none);
    a.record_more(&snap(NOW + 300, Vec::new(), vec![account(3, 0.94, NOW + 300), account(5, 0.09, NOW + 300)]), &none);
    a.record_more(&snap(NOW + 600, Vec::new(), vec![account(3, 0.95, NOW + 600), account(5, 0.09, NOW + 600)]), &none);
    let mut b = Allocation::new(events.clone());
    b.record_more(&snap(NOW + 900, Vec::new(), vec![account(3, 0.95, NOW + 900), account(5, 0.09, NOW + 900)]), &none);
    let got: Vec<(i64, String)> = rows(&b, "reading");
    assert_eq!(got.iter().map(|r| r.0).collect::<Vec<_>>(), [NOW, NOW, NOW + 600]);
    assert_eq!(got[2].1, format!("week=0.95 fable=- week_renews={0} fable_renews={0} open=1 measured_at={1}", NOW + 3600, NOW + 600));
    fs::remove_dir_all(&d).unwrap();
}

fn stamp(s: i64) -> String {
    let secs = NOW + s;
    let (h, m, sec) = ((secs % 86_400) / 3600, (secs % 3600) / 60, secs % 60);
    format!("2026-11-26T{h:02}:{m:02}:{sec:02}.000Z")
}

/// No process info for the pane: its row says `child=- timer=-`, and
/// both hold, as they hold a move; a background shell the transcript
/// has open is counted, since a live child cannot be ruled out.
#[test]
fn allocation_boundary_unread_process_tree_is_unknown_and_holds() {
    let d = root("unknown");
    let t = d.join("s.jsonl");
    let mut f = fs::File::create(&t).unwrap();
    writeln!(f, r#"{{"type":"user","timestamp":"{}","message":{{"content":[{{"type":"tool_result","content":"ok"}}]}},"toolUseResult":{{"backgroundTaskId":"b1"}}}}"#, stamp(-90)).unwrap();
    let mut a = Allocation::new(d.join("alloc_events"));
    let holds: IdMap<u64, Hold> = [(441, Hold { claude_pid: 9, ..Hold::default() })].into_iter().collect();
    a.record_more(&snap(NOW, vec![pane(441, true, &t)], Vec::new()), &holds);
    let got = rows(&a, "boundary");
    assert_eq!(got[0].1, "holds=tasks,child,timer tasks=1 oldest_s=90 helpers=0 child=- timer=- user=0 focus=0 tokens=- shells=1 agents=0 agent_tokens=-");
    fs::remove_dir_all(&d).unwrap();
}

/// A scan without the usage feed lists no pane; the transcript's place
/// is kept, so a compaction written meanwhile is a row once the feed is
/// back, not lost to a fresh read from the end.
#[test]
fn allocation_turns_kept_through_a_scan_without_the_usage_feed() {
    let d = root("nofeed");
    let t = d.join("s.jsonl");
    let mut f = fs::File::create(&t).unwrap();
    writeln!(f, r#"{{"type":"user","timestamp":"{}","message":{{"content":"go"}}}}"#, stamp(-100)).unwrap();
    let mut a = Allocation::new(d.join("alloc_events"));
    let holds: IdMap<u64, Hold> = [(441, Hold { claude_pid: 9, ..Hold::default() })].into_iter().collect();
    a.record_more(&snap(NOW, vec![pane(441, false, &t)], Vec::new()), &holds);
    writeln!(f, r#"{{"type":"system","subtype":"compact_boundary","timestamp":"{}","compactMetadata":{{"trigger":"auto","preTokens":300000}}}}"#, stamp(5)).unwrap();
    writeln!(f, r#"{{"type":"assistant","timestamp":"{}","message":{{"usage":{{"input_tokens":10,"output_tokens":5}}}}}}"#, stamp(8)).unwrap();
    let blind = Snapshot { now: NOW + 10, feed_at: None, accounts: Vec::new(), panes: Vec::new(), live: vec![441], refused_five: Vec::new() };
    a.record_more(&blind, &holds);
    a.record_more(&snap(NOW + 20, vec![pane(441, false, &t)], Vec::new()), &holds);
    assert_eq!(rows(&a, "compacted"), [(NOW + 20, format!("before=300000 after=15 trigger=auto at={}", NOW + 5))]);
    fs::remove_dir_all(&d).unwrap();
}

/// The roll-up cannot write: said once, not every scan, and said again
/// only after it has worked in between.
#[test]
fn allocation_hours_failure_logged_once_until_it_works() {
    let d = root("hoursfail");
    let blocker = d.join("alloc_hours");
    fs::write(&blocker, "").unwrap();
    let mut a = Allocation::new(d.join("alloc_events"));
    let none = IdMap::default();
    let fails = |a: &mut Allocation, at: i64| a.record_more(&snap(at, Vec::new(), Vec::new()), &none).iter().filter(|(t, _)| *t == "alloc.hours_failed").count();
    assert_eq!(fails(&mut a, NOW + 60), 1);
    assert_eq!(fails(&mut a, NOW + 120), 0, "still failing, already said");
    fs::remove_file(&blocker).unwrap();
    assert_eq!(fails(&mut a, NOW + 180), 0, "works again");
    fs::remove_dir_all(&blocker).unwrap();
    fs::write(&blocker, "").unwrap();
    assert_eq!(fails(&mut a, NOW + 3600 + 60), 1, "a new failure is said");
    fs::remove_dir_all(&d).unwrap();
}

#[test]
fn allocation_attended_is_focus_or_a_prompt_within_the_hour() {
    assert!(attended(true, None, NOW), "focus alone");
    assert!(attended(false, Some(NOW - ATTENDED_S + 1), NOW));
    assert!(!attended(false, Some(NOW - ATTENDED_S), NOW));
    assert!(!attended(false, None, NOW));
}

/// A renewal the feed omits is read as a week from each scan: a reading
/// row at each, and no renewal of the cycle.
#[test]
fn allocation_a_renewal_a_week_from_each_scan_is_a_reading_a_scan() {
    let d = root("unnamed");
    let mut a = Allocation::new(d.join("alloc_events"));
    let none = IdMap::default();
    for at in [NOW, NOW + 2] {
        let x = AccountIn { week_renews: at + 604_800, fable_renews: at + 604_800, ..account(3, 0.5, NOW) };
        a.record_more(&snap(at, Vec::new(), vec![x]), &none);
    }
    let want = |at: i64| (at, format!("week=0.5 fable=- week_renews={0} fable_renews={0} open=1 measured_at={NOW}", at + 604_800));
    assert_eq!(rows(&a, "reading"), vec![want(NOW), want(NOW + 2)]);
    assert!(rows(&a, "expiry").is_empty());
    fs::remove_dir_all(&d).unwrap();
}

/// An account with a five-hour window says it in its row, the share and
/// the renewal, and a change of it alone is a new row; one with no such
/// window writes the row as before.
#[test]
fn allocation_reading_carries_the_five_hour_window() {
    let d = root("five");
    let mut a = Allocation::new(d.join("alloc_events"));
    let none = IdMap::default();
    let renews = NOW + 9000;
    let five = |u: f64, at: i64| AccountIn { five: Some((u, Some(renews))), ..account(10, 0.9, at) };
    a.record_more(&snap(NOW, Vec::new(), vec![five(0.79, NOW), account(3, 0.5, NOW)]), &none);
    a.record_more(&snap(NOW + 300, Vec::new(), vec![five(0.82, NOW + 300), account(3, 0.5, NOW + 300)]), &none);
    a.record_more(&snap(NOW + 600, Vec::new(), vec![AccountIn { five: Some((0.0, None)), ..account(10, 0.9, NOW + 600) }]), &none);
    let got = rows(&a, "reading");
    let week = NOW + 3600;
    assert_eq!(got.len(), 4, "the plain account read the same is no row: {got:?}");
    assert_eq!(got[0].1, format!("week=0.9 fable=- week_renews={week} fable_renews={week} open=1 five=0.79 five_renews={renews} measured_at={NOW}"));
    assert_eq!(got[1].1, format!("week=0.5 fable=- week_renews={week} fable_renews={week} open=1 measured_at={NOW}"));
    assert_eq!(got[2].1, format!("week=0.9 fable=- week_renews={week} fable_renews={week} open=1 five=0.82 five_renews={renews} measured_at={}", NOW + 300));
    assert_eq!(got[3].1, format!("week=0.9 fable=- week_renews={week} fable_renews={week} open=1 five=0 five_renews=- measured_at={}", NOW + 600));
    fs::remove_dir_all(&d).unwrap();
}

/// A turn a background task's notice starts at once ends between two
/// scans, which see the pane busy throughout: its busy span starts at
/// the last turn end the transcript shows, not at the scan that first
/// saw it busy an hour ago.
#[test]
fn allocation_busy_since_moves_to_every_turn_end_the_transcript_shows() {
    let d = root("busy");
    let t = d.join("s.jsonl");
    let mut f = fs::File::create(&t).unwrap();
    let end = |s: i64| format!(r#"{{"type":"system","subtype":"turn_duration","durationMs":900,"isSidechain":false,"timestamp":"{}"}}"#, stamp(s));
    writeln!(f, "{}", end(-7200)).unwrap();
    let mut a = Allocation::new(d.join("alloc_events"));
    a.last.insert(441, super::super::allocation_adapter::Last { busy_since: Some(NOW - 3600), ..Default::default() });
    let holds: IdMap<u64, Hold> = [(441, Hold { claude_pid: 9, ..Hold::default() })].into_iter().collect();
    let since = |a: &Allocation| a.last.get(&441).and_then(|l| l.busy_since);
    a.record_more(&snap(NOW, vec![pane(441, false, &t)], Vec::new()), &holds);
    assert_eq!(since(&a), Some(NOW - 3600), "an end before the busy span leaves it");
    writeln!(f, "{}", end(-3)).unwrap();
    writeln!(f, "{}", end(-1).replace(r#""isSidechain":false"#, r#""isSidechain":true"#)).unwrap();
    a.record_more(&snap(NOW + 2, vec![pane(441, false, &t)], Vec::new()), &holds);
    assert_eq!(since(&a), Some(NOW - 3), "a subagent's turn end is not the pane's");
    // a resting pane has no busy span to move
    a.last.insert(441, super::super::allocation_adapter::Last { busy_since: None, ..Default::default() });
    writeln!(f, "{}", end(3)).unwrap();
    a.record_more(&snap(NOW + 4, vec![pane(441, true, &t)], Vec::new()), &holds);
    assert_eq!(since(&a), None);
    fs::remove_dir_all(&d).unwrap();
}

/// A long turn that ended and began again since the last scan: the scan
/// reads the turn end (`read_turns`) before it decides, and the decision
/// (`observe`) judges the turn from that end, not as one turn an hour
/// long that a move onto lapsing week may cut.
#[test]
fn allocation_a_scan_judges_a_turn_from_the_turn_end_it_read_before_deciding() {
    let d = root("busy-first");
    let t = d.join("s.jsonl");
    let mut f = fs::File::create(&t).unwrap();
    let end = |s: i64| format!(r#"{{"type":"system","subtype":"turn_duration","durationMs":900,"isSidechain":false,"timestamp":"{}"}}"#, stamp(s));
    writeln!(f, "{}", end(-7200)).unwrap();
    let mut a = Allocation::new(d.join("alloc_events"));
    let holds: IdMap<u64, Hold> = [(441, Hold { claude_pid: 9, ..Hold::default() })].into_iter().collect();
    let since = |a: &Allocation| a.last.get(&441).and_then(|l| l.busy_since);
    let busy = |at: i64| snap(at, vec![pane(441, false, &t)], Vec::new());
    a.read_turns(&busy(NOW - 4000), &holds);
    a.observe(&busy(NOW - 4000));
    assert_eq!(since(&a), Some(NOW - 4000), "busy from the scan that first saw it");
    writeln!(f, "{}", end(-1)).unwrap();
    a.read_turns(&busy(NOW), &holds);
    assert_eq!(since(&a), Some(NOW - 4000), "reading moves nothing by itself");
    a.observe(&busy(NOW));
    assert_eq!(since(&a), Some(NOW - 1), "the scan's decision reads the turn end it read");
    fs::remove_dir_all(&d).unwrap();
}
