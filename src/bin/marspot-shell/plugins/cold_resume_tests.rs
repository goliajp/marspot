//! Putting gemini and kimi back in panes whose session process started
//! afresh.

use marspot_term::id_hash::IdSet;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use marspot_proc::{ProcId, ProcTable};
use marspot_term::test_env::{EnvGuard, TempDir};

use super::*;
use crate::observe::{Observation, Session};
use crate::plugins::cold_restore::{Pace, PaneNow, STAGGER};
use crate::plugins::l3_support_tests::OpsHost;

fn never(_: &ProcRow) -> bool {
    false
}

fn gemini() -> Kind {
    Kind { agent: Agent::Gemini, op_name: "gemini.cold_restore", looks_like: never, in_pane: |_| false }
}

fn kimi() -> Kind {
    Kind { agent: Agent::Kimi, op_name: "kimi.cold_restore", looks_like: never, in_pane: |_| false }
}

fn row(sid: u64, session: &str, home: &str, model: Option<&str>) -> LastSession {
    LastSession { sid, session: session.into(), home: home.into(), cwd: Some("/w/proj".into()), model: model.map(String::from), shell: ProcId { pid: 1, start_us: 1 } }
}

fn cold(kind: Kind, rows: Vec<LastSession>) -> Cold {
    Cold { rows, pace: Pace::own(), ..Cold::new(kind) }
}

fn session(sid: u64, shell: Option<ProcId>) -> Session {
    let mut s = crate::observe::tests::session_with(Vec::new(), 0);
    s.entry.id = sid;
    s.shell = shell;
    s
}

fn obs(sids: &[u64]) -> Observation {
    Observation { at: Instant::now(), table: ProcTable::from_rows(Vec::new()), sessions: sids.iter().map(|sid| session(*sid, Some(young_shell()))).collect() }
}

fn young_shell() -> ProcId {
    let us = (SystemTime::now() - Duration::from_secs(5)).duration_since(SystemTime::UNIX_EPOCH).unwrap().as_micros() as u64;
    ProcId { pid: 4242, start_us: us }
}

fn new_shell(_: u64) -> Option<PaneNow> {
    Some(PaneNow { shell: young_shell(), idle_shell: true, last_input: None })
}

fn host(dir: &TempDir) -> OpsHost {
    OpsHost::new(dir.join("state"), Arc::new(crate::plugins::l3_support_tests::NoPane))
}

const GEMINI_ID: &str = "11111111-2222-4333-8444-555555555555";

#[test]
fn a_new_shell_gets_its_gemini_session_back_on_its_model_under_its_home() {
    let dir = TempDir::new("gemini-cold");
    let host = host(&dir);
    let mut c = cold(gemini(), vec![row(31, GEMINI_ID, "/Users/x/.gemini-profile-2", Some("gemini-3-pro"))]);
    c.restore(&host, &obs(&[31]), &[], &IdSet::default(), new_shell);
    let sent = host.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    let line = &sent[0].1;
    assert!(!line.contains('\x03'), "nothing is interrupted first: {line:?}");
    for want in ["GEMINI_CLI_HOME='/Users/x/.gemini-profile-2'", &format!("gemini -m gemini-3-pro --resume {GEMINI_ID}"), "( cd '/w/proj' && "] {
        assert!(line.contains(want), "{want} missing from {line}");
    }
    let labels = host.submitted.lock().unwrap()[0].1.clone();
    let at = |l: &str| labels.iter().position(|x| *x == l).unwrap_or_else(|| panic!("{l} in {labels:?}"));
    assert_eq!(at("untouched") + 1, at("resume"), "checked right before the line: {labels:?}");
    let logged = host.logged.lock().unwrap().clone();
    assert!(logged.iter().any(|(e, l)| e == "cold_restore.start" && l.contains("pane 31") && l.contains("on P2")), "{logged:?}");
    c.pace.set_last_start(None);
    c.restore(&host, &obs(&[31]), &[], &IdSet::default(), new_shell);
    assert_eq!(host.sent.lock().unwrap().len(), 1, "once per pane in one process");
}

#[test]
fn a_kimi_session_comes_back_by_its_id_and_keeps_its_own_model() {
    let dir = TempDir::new("kimi-cold");
    let host = host(&dir);
    // its mode is read off its record: one that set none, under a home
    // that starts in manual
    let home = dir.path().join(".kimi-code-profile-3");
    crate::plugins::kimi::fixture::session(&home, "session_7", "", None);
    let mut c = cold(kimi(), vec![row(32, "session_7", home.to_str().unwrap(), None)]);
    c.restore(&host, &obs(&[32]), &[], &IdSet::default(), new_shell);
    let line = host.sent.lock().unwrap()[0].1.clone();
    assert!(line.contains(&format!("KIMI_CODE_HOME='{}'", home.display())) && line.contains("kimi --session session_7"), "{line}");
    assert!(!line.contains(" -m "), "a resumed kimi session restores its own model: {line}");
}

#[test]
fn restores_are_staggered_and_skip_open_typed_and_busy_panes() {
    let dir = TempDir::new("gemini-cold-pace");
    let host = host(&dir);
    let home = "/Users/x/.gemini-profile-2";
    let mut c = cold(gemini(), (1..=4).map(|s| row(s, &format!("s-{s}"), home, None)).collect());
    let with: IdSet<u64> = [3].into_iter().collect();
    let bound = [Bound { sid: 9, session: "s-2".into(), home: home.into(), cwd: None, model: None }];
    let o = obs(&[1, 2, 3, 4, 9]);
    c.restore(&host, &o, &bound, &with, new_shell);
    c.restore(&host, &o, &bound, &with, new_shell);
    let sids = |h: &OpsHost| h.sent.lock().unwrap().iter().map(|(s, _)| *s).collect::<Vec<_>>();
    assert_eq!(sids(&host), vec![1], "the second waits its turn");
    c.pace.set_last_start(Some(Instant::now() - STAGGER - Duration::from_secs(1)));
    let typed = |_: u64| Some(PaneNow { shell: young_shell(), idle_shell: true, last_input: Some(SystemTime::now()) });
    c.restore(&host, &o, &bound, &with, typed);
    let busy = |_: u64| Some(PaneNow { shell: young_shell(), idle_shell: false, last_input: None });
    c.restore(&host, &o, &bound, &with, busy);
    assert_eq!(sids(&host), vec![1], "a pane typed into or with a program in front is the person's");
    c.restore(&host, &o, &bound, &with, new_shell);
    assert_eq!(sids(&host), vec![1, 4], "pane 2's session is open in pane 9 and pane 3 runs gemini");
}

#[test]
fn a_bound_session_is_written_read_back_and_forgotten_when_its_pane_closes() {
    let dir = TempDir::new("kimi-cold-note");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state"));
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(7)).unwrap();
    let host = host(&dir);
    let mut c = cold(kimi(), Vec::new());
    let bound = [Bound { sid: 7, session: "session_1".into(), home: "/Users/x/.kimi-code".into(), cwd: Some("/w".into()), model: None }];
    c.note(&host, &obs(&[7]), &bound, &[7].into_iter().collect());
    let saved = std::fs::read_to_string(dir.join("state").join("last_bound.tsv")).unwrap();
    assert!(saved.starts_with("7\tsession_1\t4242\t") && saved.ends_with("\t/Users/x/.kimi-code\t/w\t\n"), "{saved}");
    let mut next = Cold::new(kimi());
    next.load(&host);
    assert_eq!(next.rows, c.rows);
    marspot_term::session_registry::mark_closed(7).unwrap();
    c.note(&host, &obs(&[7]), &[], &IdSet::default());
    assert!(c.rows.is_empty());
}

#[test]
fn rows_that_could_not_go_on_a_command_line_are_not_kept() {
    let text = "1\tok-1\t5\t6\t/h\t/w\tm\n2\t-rf\t5\t6\t/h\t\t\n3\ta b\t5\t6\t/h\t\t\n4\tok-4\t5\t6\t/h;x\t\t\njunk\n5\tok-1\t5\t6\t/h\t\t\n";
    let rows = decode(text);
    assert_eq!(rows.iter().map(|r| r.sid).collect::<Vec<_>>(), vec![5], "a session named twice is the later pane's");
    assert_eq!(decode(&encode(&rows)), rows);
}

#[test]
fn a_failed_restore_forgets_the_pane() {
    let dir = TempDir::new("gemini-cold-failed");
    let host = host(&dir);
    let mut c = cold(gemini(), vec![row(9, "a-9", "/h", None), row(10, "a-10", "/h", None)]);
    c.ends.lock().unwrap().push((9, pty_op::OpOutcome::TimedOut { step: 5, label: "await_process" }));
    c.ends.lock().unwrap().push((10, pty_op::OpOutcome::Done));
    c.settle(&host);
    assert_eq!(c.rows.iter().map(|r| r.sid).collect::<Vec<_>>(), vec![10]);
}
