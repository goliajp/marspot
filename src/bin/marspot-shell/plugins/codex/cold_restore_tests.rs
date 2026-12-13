//! Putting codex back in panes whose session process started afresh.

use marspot_term::id_hash::IdSet;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use marspot_proc::{ProcId, ProcTable};
use marspot_term::test_env::{EnvGuard, TempDir};

use super::super::cold_record::LastThread;
use super::super::CodexPlugin;
use super::{Bound, Cold};
use crate::observe::{Observation, Session};
use crate::plugins::cold_restore::{Pace, PaneNow, STAGGER};
use crate::plugins::l3_support_tests::OpsHost;
use crate::plugins::pty_op;

#[path = "cold_restore_l3_tests.rs"]
mod cold_restore_l3;

fn thread(sid: u64) -> String {
    format!("01a133f4-8e7b-7331-9630-{sid:012}")
}

fn row(sid: u64) -> LastThread {
    LastThread {
        sid,
        thread: thread(sid),
        home: "/Users/x/.codex-profile-2".into(),
        cwd: Some("/w/proj".into()),
        model: Some("gpt-5.5".into()),
        shell: ProcId { pid: 1, start_us: 1 },
    }
}

fn session(sid: u64, shell: Option<ProcId>) -> Session {
    let mut s = crate::observe::tests::session_with(Vec::new(), 0);
    s.entry.id = sid;
    s.shell = shell;
    s
}

fn obs(sids: &[u64]) -> Observation {
    let sessions = sids.iter().map(|sid| session(*sid, Some(young_shell()))).collect();
    Observation { at: Instant::now(), table: ProcTable::from_rows(Vec::new()), sessions }
}

/// A shell started a moment ago, so inside the window.
fn young_shell() -> ProcId {
    let us = (SystemTime::now() - Duration::from_secs(5)).duration_since(SystemTime::UNIX_EPOCH).unwrap().as_micros() as u64;
    ProcId { pid: 4242, start_us: us }
}

fn new_shell(_: u64) -> Option<PaneNow> {
    Some(PaneNow { shell: young_shell(), idle_shell: true, last_input: None })
}

fn plugin_with(rows: Vec<LastThread>) -> CodexPlugin {
    let mut plugin = CodexPlugin::new();
    plugin.cold = Cold { rows, pace: Pace::own(), ..Cold::default() };
    plugin
}

fn host(dir: &TempDir) -> OpsHost {
    OpsHost::new(dir.join("state"), Arc::new(crate::plugins::l3_support_tests::NoPane))
}

fn sids(h: &OpsHost) -> Vec<u64> {
    h.sent.lock().unwrap().iter().map(|(s, _)| *s).collect()
}

/// After the restart a codex pane sits at an empty shell; its thread
/// comes back under the home it ran under, on its model, in its
/// directory, with nothing interrupted first.
#[test]
fn a_new_shell_gets_its_codex_thread_back_under_the_home_it_ran_on() {
    let dir = TempDir::new("codex-cold-same");
    let host = host(&dir);
    let mut plugin = plugin_with(vec![row(483)]);
    let none = IdSet::default();
    plugin.cold_restore(&host, &obs(&[483]), &[], &none, new_shell);
    let sent = host.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    let line = &sent[0].1;
    assert!(!line.contains('\x03'), "nothing is interrupted first: {line:?}");
    for want in ["CODEX_HOME='/Users/x/.codex-profile-2'", &format!("codex resume {} -m gpt-5.5", thread(483)), "( cd '/w/proj' && "] {
        assert!(line.contains(want), "{want} missing from {line}");
    }
    let labels = host.submitted.lock().unwrap()[0].1.clone();
    let at = |l: &str| labels.iter().position(|x| *x == l).unwrap_or_else(|| panic!("{l} in {labels:?}"));
    assert!(at("confirm_thread") < at("untouched"), "check live claims before the final input check: {labels:?}");
    assert_eq!(at("untouched") + 1, at("resume"), "checked right before the line: {labels:?}");
    assert!(at("resume") < at("first_frame"), "{labels:?}");
    let logged = host.logged.lock().unwrap().clone();
    let start = logged.iter().find(|(e, _)| e == "cold_restore.start").expect("a start line");
    assert!(start.1.contains("pane 483") && start.1.contains("on P2 (the account it ran on)"), "{}", start.1);
    plugin.cold.pace.set_last_start(None);
    plugin.cold_restore(&host, &obs(&[483]), &[], &none, new_shell);
    assert_eq!(host.sent.lock().unwrap().len(), 1, "once per pane in one process");
}

/// One restore per `STAGGER`; a pane running codex, a pane whose thread
/// is open elsewhere, and a pane mid-switch owe nothing.
#[test]
fn restores_are_staggered_and_skip_panes_with_codex_or_a_thread_open_elsewhere() {
    let dir = TempDir::new("codex-cold-stagger");
    let host = host(&dir);
    let mut plugin = plugin_with((1..=4).map(row).collect());
    let with_codex: IdSet<u64> = [3].into_iter().collect();
    // pane 9 runs pane 2's thread now
    let bound = [Bound { recordable: true, sid: 9, thread: thread(2), home: "/Users/x/.codex-profile-2".into(), cwd: None, model: None }];
    let o = obs(&[1, 2, 3, 4, 9]);
    plugin.cold_restore(&host, &o, &bound, &with_codex, new_shell);
    plugin.cold_restore(&host, &o, &bound, &with_codex, new_shell);
    assert_eq!(sids(&host), vec![1], "the second waits its turn");
    for _ in 0..2 {
        plugin.cold.pace.set_last_start(Some(Instant::now() - STAGGER - Duration::from_secs(1)));
        plugin.cold_restore(&host, &o, &bound, &with_codex, new_shell);
    }
    assert_eq!(sids(&host), vec![1, 4]);
}

/// A thread named by two rows is resumed in one pane at most, and a
/// pane whose session process is not running is waited for.
#[test]
fn a_thread_is_resumed_once_and_a_pane_not_back_yet_waits() {
    let dir = TempDir::new("codex-cold-dup");
    let host = host(&dir);
    let twin = LastThread { thread: thread(1), ..row(3) };
    let mut plugin = plugin_with(vec![row(1), twin, row(5)]);
    let mut o = obs(&[1, 3, 5]);
    o.sessions[2].live = false;
    let none = IdSet::default();
    for _ in 0..3 {
        plugin.cold_restore(&host, &o, &[], &none, new_shell);
        plugin.cold.pace.set_last_start(None);
    }
    assert_eq!(sids(&host), vec![1], "the same thread is not resumed in pane 3, pane 5 is not back");
}

/// The person typed into the pane after its new shell started: a half
/// typed command is theirs.
#[test]
fn a_pane_typed_into_since_its_shell_started_is_left_alone() {
    let dir = TempDir::new("codex-cold-typed");
    let host = host(&dir);
    let mut plugin = plugin_with(vec![row(5)]);
    let none = IdSet::default();
    let typed = |_: u64| Some(PaneNow { shell: young_shell(), idle_shell: true, last_input: Some(SystemTime::now()) });
    plugin.cold_restore(&host, &obs(&[5]), &[], &none, typed);
    assert!(host.sent.lock().unwrap().is_empty());
    let busy = |_: u64| Some(PaneNow { shell: young_shell(), idle_shell: false, last_input: None });
    plugin.cold_restore(&host, &obs(&[5]), &[], &none, busy);
    assert!(host.sent.lock().unwrap().is_empty(), "a program in front");
}

/// A codex pane's thread goes to disk when it is known, and comes back
/// in the next process.
#[test]
fn a_bound_thread_is_written_and_read_back() {
    let dir = TempDir::new("codex-cold-note");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state"));
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(7)).unwrap();
    let host = host(&dir);
    let mut plugin = plugin_with(Vec::new());
    let bound = [Bound { recordable: true, sid: 7, thread: thread(7), home: "/Users/x/.codex-profile-3".into(), cwd: Some("/w".into()), model: Some("gpt-5.5".into()) }];
    let with_codex: IdSet<u64> = [7].into_iter().collect();
    plugin.note_threads(&host, &obs(&[7]), &bound, &with_codex);
    let saved = std::fs::read_to_string(dir.join("state").join("last_bound.tsv")).unwrap();
    assert!(saved.starts_with(&format!("7\t{}\t4242\t", thread(7))) && saved.contains("/Users/x/.codex-profile-3\t/w\tgpt-5.5"), "{saved}");
    let mut next = CodexPlugin::new();
    next.load_last_bound(&host);
    assert_eq!(next.cold.rows, plugin.cold.rows);

    // the app closed the pane: its row goes
    marspot_term::session_registry::mark_closed(7).unwrap();
    plugin.note_threads(&host, &obs(&[7]), &[], &IdSet::default());
    assert!(plugin.cold.rows.is_empty());
    assert_eq!(std::fs::read_to_string(dir.join("state").join("last_bound.tsv")).unwrap(), "");
}

#[test]
fn a_conflicting_viewer_neither_owns_a_recovery_row_nor_reopens_its_thread() {
    let dir = TempDir::new("codex-cold-conflict");
    let h = host(&dir);
    let original = row(7);
    let mut plugin = plugin_with(vec![original.clone()]);
    let b = Bound {
        sid: 9, thread: thread(7), home: original.home.clone(), cwd: Some("/w/other".into()),
        model: None, recordable: false,
    };
    let o = obs(&[7, 9]);
    plugin.note_threads(&h, &o, std::slice::from_ref(&b), &IdSet::from_iter([7, 9]));
    assert_eq!(plugin.cold.rows, [original]);
    plugin.cold_restore(&h, &o, &[b], &IdSet::from_iter([9]), new_shell);
    assert!(sids(&h).is_empty(), "the contested thread is already open");
}

/// A restore that does not bring codex back is not tried again by the
/// next process.
#[test]
fn a_failed_restore_forgets_the_pane() {
    let dir = TempDir::new("codex-cold-failed");
    let host = host(&dir);
    let mut plugin = plugin_with(vec![row(9), row(10)]);
    let ends = Arc::clone(&plugin.cold.ends);
    ends.lock().unwrap().push((9, pty_op::OpOutcome::TimedOut { step: 5, label: "await_process" }));
    ends.lock().unwrap().push((10, pty_op::OpOutcome::Done));
    plugin.settle_cold_ends(&host);
    assert_eq!(plugin.cold.rows.iter().map(|r| r.sid).collect::<Vec<_>>(), vec![10]);
    let saved = std::fs::read_to_string(dir.join("state").join("last_bound.tsv")).unwrap();
    assert!(!saved.contains(&thread(9)), "{saved}");
}

fn rollout(home: &std::path::Path, thread: &str, cwd: &str, model: &str) {
    let day = home.join("sessions/2026/11/28");
    std::fs::create_dir_all(&day).unwrap();
    let meta = format!(r#"{{"type":"session_meta","payload":{{"cwd":"{cwd}"}}}}"#);
    let turn = format!(r#"{{"type":"turn_context","payload":{{"cwd":"{cwd}","model":"{model}","effort":"high"}}}}"#);
    std::fs::write(day.join(format!("rollout-2026-11-28T01-00-00-{thread}.jsonl")), format!("{meta}\n{turn}\n")).unwrap();
}

/// The model a pane's row keeps is its own thread's: another thread of
/// the same directory, or the account's default, would resume it on
/// the wrong one.  Unknown, the resume names none.
#[test]
fn a_row_keeps_only_its_own_threads_model_and_a_resume_names_no_other() {
    let dir = TempDir::new("codex-cold-model");
    let home = dir.join("codex-home");
    rollout(&home, &thread(1), "/w", "gpt-5.5");
    let mut index = super::super::rollout::RolloutIndex::default();
    assert!(index.facts_for_pane(&home, Some("/w"), None).is_some());
    assert_eq!(index.facts_for_pane(&home, Some("/w"), Some(&thread(1))).and_then(|facts| facts.model).as_deref(), Some("gpt-5.5"));
    assert_eq!(index.facts_for_pane(&home, Some("/w"), Some(&thread(2))), None, "the directory's facts are thread 1's");

    let host = host(&dir);
    let home_s = home.to_str().unwrap().to_string();
    let unknown = LastThread { home: home_s.clone(), model: None, ..row(2) };
    let mut plugin = plugin_with(vec![unknown]);
    plugin.cold_restore(&host, &obs(&[2]), &[], &IdSet::default(), new_shell);
    let line = host.sent.lock().unwrap()[0].1.clone();
    assert!(line.contains(&format!("codex resume {}", thread(2))) && !line.contains(" -m "), "no model of its own, none named: {line}");

    let known = LastThread { home: home_s, model: None, ..row(1) };
    let mut plugin = plugin_with(vec![known]);
    plugin.cold_restore(&host, &obs(&[1]), &[], &IdSet::default(), new_shell);
    let line = host.sent.lock().unwrap()[1].1.clone();
    assert!(line.contains(&format!("codex resume {} -m gpt-5.5", thread(1))), "its own rollout's model: {line}");
}

/// A pane the claude plugin already restored is not restored again by
/// codex, and its row keeps no tick coming.
#[test]
fn a_pane_restored_by_another_agent_is_not_restored_again() {
    let dir = TempDir::new("codex-cold-claimed");
    let host = host(&dir);
    let mut plugin = plugin_with(vec![row(6)]);
    let claude = plugin.cold.pace.clone();
    assert!(claude.claim(6));
    let o = obs(&[6]);
    assert!(!plugin.cold_pending(&o));
    plugin.cold_restore(&host, &o, &[], &IdSet::default(), new_shell);
    assert!(host.sent.lock().unwrap().is_empty());
}

/// A host whose op queue refuses every run.
struct Refusing(std::path::PathBuf);

impl crate::plugins::PluginHost for Refusing {
    fn state_dir(&self) -> Result<std::path::PathBuf, crate::plugins::PluginError> {
        std::fs::create_dir_all(&self.0)?;
        Ok(self.0.clone())
    }
    fn log(&self, _: crate::plugins::LogLevel, _: &str, _: &str) {}
    fn submit_pty_op_at(&self, _: u64, _: pty_op::PtyOp, _: usize) -> Result<(), crate::plugins::PluginError> {
        Err(crate::plugins::PluginError::Other("queue full".into()))
    }
}

/// A restore the queue refused is not tried again, and its row goes,
/// so no tick keeps coming for it.
#[test]
fn a_refused_restore_drops_the_row() {
    let dir = TempDir::new("codex-cold-refused");
    let host = Refusing(dir.join("state"));
    let mut plugin = plugin_with(vec![row(4)]);
    let o = obs(&[4]);
    assert!(plugin.cold_pending(&o));
    plugin.cold_restore(&host, &o, &[], &IdSet::default(), new_shell);
    assert!(plugin.cold.rows.is_empty());
    assert!(!plugin.cold_pending(&o));
    assert_eq!(std::fs::read_to_string(dir.join("state").join("last_bound.tsv")).unwrap(), "");
}
