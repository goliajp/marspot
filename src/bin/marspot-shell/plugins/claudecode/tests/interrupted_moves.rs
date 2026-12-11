//! A move of a pane whose transcript shows background tasks running
//! writes an `interrupted` fact beside its `moved` fact; a move of a
//! pane with none running writes only the `moved` fact.

use super::super::allocation_adapter::Allocation;
use super::super::allocation_inputs::{PaneIn, Snapshot};
use super::super::allocation_more::Hold;
use super::*;
use crate::plugins::allocation::Class;
use marspot_term::id_hash::IdMap;

fn now() -> i64 {
    SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

fn stamp(secs: i64) -> String {
    let (h, m, s) = ((secs % 86_400) / 3600, (secs % 3600) / 60, secs % 60);
    let day = super::super::allocation_events::ymd(secs);
    format!("{}-{}-{}T{h:02}:{m:02}:{s:02}.000Z", &day[..4], &day[4..6], &day[6..])
}

/// A scan of pane `sid` whose transcript holds `lines`, published for
/// the main thread as the worker publishes it.
fn scanned(home: &Path, sid: u64, lines: &[String], at: i64) {
    let t = home.join(format!("t-{sid}.jsonl"));
    fs::write(&t, lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    let pane = PaneIn { sid, profile: 1, number: 1, class: Class::Plain, marked_at: None, refused_at: None, resting: true, helper: false, out: false, transcript: Some(t), session: None, cwd: None };
    let snap = Snapshot { now: at, feed_at: Some(at), accounts: Vec::new(), panes: vec![pane], live: vec![sid], refused_five: Vec::new() };
    let holds: IdMap<u64, Hold> = [(sid, Hold { child: Some(false), timer: Some(false), claude_pid: 9, ..Hold::default() })].into_iter().collect();
    let mut a = Allocation::new(home.join("scan_events"));
    a.record_more(&snap, &holds);
    super::super::allocation_exec::publish_open(&a, &snap, &holds);
}

fn facts(plugin: &mut ClaudecodePlugin, sid: u64) -> Vec<(String, Option<u8>, String)> {
    let all = plugin.alloc_moved.log().read_since(now() - 600, now() + 60);
    all.into_iter().filter(|e| e.sid == sid).map(|e| (e.kind, e.profile, e.detail)).collect()
}

#[test]
fn a_move_with_background_tasks_running_records_what_it_interrupted() {
    let home = quota_home("interrupted");
    let host = FakeHost::new(home.join("state"));
    let mut plugin = stranded_plugin(pane_on_p1(&home, "u-77"), 77);
    let at = now() - 20;
    let started = format!(r#"{{"type":"user","timestamp":"{}","message":{{"content":[{{"type":"tool_result","content":"ok"}}]}},"toolUseResult":{{"isAsync":true,"agentId":"a1"}}}}"#, stamp(at - 100));
    scanned(&home, 77, &[started], at);
    plugin.record_moved(&host, 77, 1, 2, Class::Plain, "leave_early among=P2", None, None);
    let got = facts(&mut plugin, 77);
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!((got[0].0.as_str(), got[0].1, got[0].2.as_str()), ("moved", Some(2), "from=P1 why=leave_early among=P2"));
    assert_eq!((got[1].0.as_str(), got[1].1), ("interrupted", Some(1)), "under the account the tasks ran on");
    let oldest: i64 = got[1].2.split(' ').find_map(|w| w.strip_prefix("oldest_s=")).unwrap().parse().unwrap();
    assert!((120..=125).contains(&oldest), "its age at the move, not at the scan: {}", got[1].2);
    assert_eq!(got[1].2, format!("tasks=1 oldest_s={oldest} why=leave_early shells=0 agents=1 agent_tokens=-"));
}

#[test]
fn a_move_with_no_background_task_records_only_the_move() {
    let home = quota_home("not-interrupted");
    let host = FakeHost::new(home.join("state"));
    let mut plugin = stranded_plugin(pane_on_p1(&home, "u-78"), 78);
    let at = now();
    let prompt = format!(r#"{{"type":"user","timestamp":"{}","message":{{"content":"keep going"}}}}"#, stamp(at - 100));
    scanned(&home, 78, &[prompt], at);
    plugin.record_moved(&host, 78, 1, 2, Class::Plain, "out", None, None);
    let got = facts(&mut plugin, 78);
    assert_eq!(got.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["moved"], "{got:?}");
    // a pane the last scan did not list has nothing known to interrupt
    plugin.record_moved(&host, 79, 1, 2, Class::Plain, "out", None, None);
    assert_eq!(facts(&mut plugin, 79).iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["moved"]);
}
