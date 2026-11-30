//! A start that leaves out a flag whose file is gone, values no line
//! editor can be typed as they are, and the main thread's start that
//! waits for its flags instead of looking for files itself.

use std::sync::Arc;
use std::time::{Duration, Instant};

use marspot::pidtree::ProcTable;
use marspot_term::test_env::{EnvGuard, TempDir};

use super::carry::{Carry, MARK, append};
use super::*;
use crate::observe::tests::{entry, row};
use crate::plugins::pty_op::{Job, PtyCommand, PtyOp, Step, StepKind};

pub(super) fn w(s: &str) -> Vec<String> {
    s.split_whitespace().map(String::from).collect()
}

/// Pane `sid` with its shell (pid 2) running claude as `pid` with `argv`.
pub(super) fn claude_at(sid: u64, pid: i32, argv: Vec<String>) -> Observation {
    let argv: Arc<[String]> = argv.into();
    Observation::from_parts(
        Instant::now(),
        ProcTable::from_rows(vec![row(2, 1, "zsh"), row(pid, 2, "claude")]),
        vec![(entry(sid, 0, 2), true)],
        move |r| (r.pid == pid).then(|| Arc::clone(&argv)),
    )
}

pub(super) fn front(s: &Session) -> Option<&Proc> {
    s.descendants.iter().find(|p| p.row.comm == "claude")
}

/// The claude marspot started without a flag whose file was gone does
/// not take the flag off the pane's record; once the file is back, the
/// next start carries it again.  A claude the person started with other
/// flags still replaces the record.
#[test]
fn a_flag_left_out_for_a_missing_file_stays_on_record_and_comes_back_with_the_file() {
    let dir = TempDir::new("flags-missing-file");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state"));
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(51)).unwrap();
    let role = dir.join("role.md").display().to_string();
    let flags = vec!["--append-system-prompt-file".to_string(), role.clone(), "--add-dir".into(), "/w/lib".into()];
    let argv = |words: &[String]| std::iter::once("claude".to_string()).chain(words.iter().cloned()).collect::<Vec<_>>();

    note(&claude_at(51, 4, argv(&flags)), Agent::Claude, front);
    assert_eq!(of(51, Agent::Claude), flags, "read off the running claude");

    let first = for_start(Some(51), Agent::Claude, None).words();
    assert_eq!(first, w("--add-dir /w/lib"), "the file is not there");
    let own = dir.join("state/claude-mcp.json").display().to_string();
    let restarted = argv(&[first, vec!["--mcp-config".into(), own]].concat());
    note(&claude_at(51, 5, restarted), Agent::Claude, front);
    assert_eq!(of(51, Agent::Claude), flags, "marspot's own start leaves the record alone");
    let text = std::fs::read_to_string(dir.join("state").join(FILE)).unwrap();
    assert!(text.contains(&role), "{text}");

    std::fs::write(&role, "you are the cto\n").unwrap();
    assert_eq!(for_start(Some(51), Agent::Claude, None).words(), flags, "the file is back");

    note(&claude_at(51, 6, argv(&w("--add-dir /w/other"))), Agent::Claude, front);
    assert_eq!(of(51, Agent::Claude), w("--add-dir /w/other"), "started by the person, not by marspot");
}

/// A shell that took over by self-execv knows nothing of the start the
/// one before it made, and reads the running claude's argv afresh: the
/// flag that start left out for a gone file stays on record.
#[test]
fn a_flag_left_out_for_a_missing_file_stays_on_record_across_a_new_shell_process() {
    let dir = TempDir::new("flags-missing-execv");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state"));
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(54)).unwrap();
    let role = dir.join("role.md").display().to_string();
    let flags = vec!["--append-system-prompt-file".to_string(), role.clone(), "--add-dir".into(), "/w/lib".into()];
    let argv = |words: &[String]| std::iter::once("claude".to_string()).chain(words.iter().cloned()).collect::<Vec<_>>();
    give(54, Agent::Claude, flags.clone());
    let first = for_start(Some(54), Agent::Claude, None).words();
    assert_eq!(first, w("--add-dir /w/lib"));
    let text = std::fs::read_to_string(dir.join("state").join(FILE)).unwrap();
    assert!(text.contains(&format!("54\tclaude\tleft\t--append-system-prompt-file\t{role}\n")), "{text}");

    // what a new shell process starts with: nothing in memory
    *TABLE.lock().unwrap() = None;
    *READ_FROM.lock().unwrap() = None;
    note(&claude_at(54, 5, argv(&first)), Agent::Claude, front);
    assert_eq!(of(54, Agent::Claude), flags, "the start before the execv leaves the record alone");
    std::fs::write(&role, "x").unwrap();
    assert_eq!(for_start(Some(54), Agent::Claude, None).words(), flags, "and the file comes back with it");
    let text = std::fs::read_to_string(dir.join("state").join(FILE)).unwrap();
    assert!(!text.contains("\tleft\t"), "nothing left out now: {text}");
}

/// A kept pane opened again as another pane: the start in the new pane
/// takes the gone pane's flags, the new pane keeps them as its own once
/// its claude runs, and they outlive the gone pane's row.
#[test]
fn a_kept_pane_opened_again_as_another_pane_keeps_its_flags_as_its_own() {
    let dir = TempDir::new("flags-reopened");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state"));
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(77)).unwrap();
    let flags = w("--append-system-prompt be-brief --add-dir /w/lib");
    give(76, Agent::Claude, flags.clone());
    assert_eq!(for_pane(76, 77, Agent::Claude, None).words(), flags);
    let argv = std::iter::once("claude".to_string()).chain(flags.iter().cloned()).collect();
    note(&claude_at(77, 8, argv), Agent::Claude, front);
    assert_eq!(of(77, Agent::Claude), flags, "the new pane's own");
    assert!(of(76, Agent::Claude).is_empty(), "the gone pane's row is gone");
    let text = std::fs::read_to_string(dir.join("state").join(FILE)).unwrap();
    assert!(text.starts_with("77\tclaude\tgiven\t"), "{text}");
}

/// A multi-line prompt, a tab, a single quote and a backslash are kept
/// whole in the file and on the line, and never fail the line.
#[test]
fn a_value_with_a_newline_a_tab_or_a_quote_is_kept_whole_and_typed_whole() {
    let dir = TempDir::new("flags-odd-values");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state"));
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(52)).unwrap();
    let words = vec![
        "--append-system-prompt".to_string(),
        "be brief.\nsay little,\tit's \\ fine".to_string(),
        "--add-dir".to_string(),
        "/Users/x/Dora's notes".to_string(),
    ];
    assert_eq!(allow::carried_given(kind(Agent::Claude), &words).unwrap(), words, "not refused");
    let rows = vec![Row { sid: 52, agent: Agent::Claude, source: Source::Given, words: words.clone(), left_out: Vec::new() }];
    let text = encode(&rows);
    assert_eq!(text.lines().count(), 1, "one line: {text:?}");
    assert_eq!(text.split('\t').count(), 7, "one field per word: {text:?}");
    assert_eq!(decode(&text), rows);

    give(52, Agent::Claude, words.clone());
    let file = std::fs::read_to_string(dir.join("state").join(FILE)).unwrap();
    assert_eq!(decode(&file), rows, "the file reads back as given");

    let line = append(PtyCommand::new("claude"), &for_start(Some(52), Agent::Claude, None).words()).to_bytes().expect("a line");
    assert_eq!(
        String::from_utf8(line).unwrap(),
        "claude --append-system-prompt $'be brief.\\nsay little,\\tit\\x27s \\\\ fine' --add-dir '/Users/x/Dora'\\''s notes'\r",
    );
}

/// Built on the main thread, a start whose flags name files writes its
/// line with a placeholder; its first step waits for the thread that
/// looked for the files, and the line it types has the flags whose file
/// is there and no placeholder.
#[test]
fn a_start_built_on_the_main_thread_waits_for_the_file_check() {
    let dir = TempDir::new("flags-later");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state"));
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(53)).unwrap();
    let role = dir.join("role.md");
    std::fs::write(&role, "x").unwrap();
    let gone = dir.join("gone.json").display().to_string();
    give(53, Agent::Claude, vec!["--append-system-prompt-file".into(), role.display().to_string(), "--mcp-config".into(), gone.clone()]);

    let carry = Carry::later(53, Agent::Claude, None);
    assert_eq!(carry.words(), [MARK]);
    let line = carry.append(PtyCommand::new("claude").arg("--resume").arg("u-1")).to_bytes().unwrap();
    let op = carry.op(PtyOp::new("t.start").step(Step::settle(Duration::from_millis(1)).named("before")).shell_line(4200, line, "start")).expect("an op");
    assert_eq!(op.steps[0].label, "carried_flags");
    let StepKind::AwaitJob(waited) = &op.steps[0].kind else { panic!("the first step waits") };
    let at = op.index_of("start").unwrap();
    let StepKind::SendJob { job, unready } = &op.steps[at].kind else { panic!("the line is the job's") };
    assert!(Arc::ptr_eq(waited, job));
    assert_eq!(String::from_utf8_lossy(unready), "claude --resume u-1\r");
    let end = Instant::now() + Duration::from_secs(10);
    while job.poll().is_none() {
        assert!(Instant::now() < end, "the file check never finished");
        std::thread::sleep(Duration::from_millis(10));
    }
    let want = append(PtyCommand::new("claude").arg("--resume").arg("u-1"), &["--append-system-prompt-file".into(), role.display().to_string()]).to_bytes().unwrap();
    assert_eq!(job.text().unwrap().into_bytes(), want, "the file that is there, not {gone}");
}

/// Changes made on the main thread before the file of flags is loaded
/// apply in the order they were made, and the table is not taken as
/// known until they have.
#[test]
fn changes_before_the_table_loads_apply_in_order() {
    let dir = TempDir::new("flags-load-order");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state"));
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(57)).unwrap();
    let argv = |d: &str| vec!["claude".to_string(), "--add-dir".into(), d.to_string()];
    super::io::AS_MAIN.with(|m| m.set(true));
    for i in 0..40 {
        give(57, Agent::Claude, w(&format!("--add-dir /w/given-{i}")));
        note(&claude_at(57, 100 + i, argv(&format!("/w/seen-{i}"))), Agent::Claude, front);
    }
    super::io::AS_MAIN.with(|m| m.set(false));
    // the load runs on its own thread: 0.02 s idle, past 10 s beside other jobs at load 30
    let end = Instant::now() + Duration::from_secs(60);
    let known = loop {
        if let Some(k) = of_now(57, Agent::Claude) {
            break k;
        }
        assert!(Instant::now() < end, "the table never loaded");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(known, w("--add-dir /w/seen-39"), "the last change made is the one that stands");
    while !std::fs::read_to_string(dir.join("state").join(FILE)).unwrap_or_default().contains("/w/seen-39") {
        assert!(Instant::now() < end, "never written");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The line `cmd` and its flags type, as a start built on the main
/// thread writes it with the placeholder, and its run.
pub(super) fn later_op(sid: u64) -> PtyOp {
    let carry = Carry::later(sid, Agent::Claude, None);
    let line = carry.append(PtyCommand::new("claude")).to_bytes().unwrap();
    carry.op(PtyOp::new("t.start").shell_line(4200, line, "start")).expect("an op")
}

pub(super) fn job_of(op: &PtyOp) -> (Arc<Job>, String) {
    let StepKind::SendJob { job, unready } = &op.steps[op.index_of("start").unwrap()].kind else { panic!("the line is the job's") };
    (Arc::clone(job), String::from_utf8(unready.clone()).unwrap())
}

/// A look for files that hangs (a dead network volume) is one thread
/// for the pane: a second start waits on it.  Each start is offered its
/// line with the flags that need no look while the file is not looked
/// for, and gets the whole line once the look is done.
#[test]
fn one_look_for_files_runs_per_pane_and_a_start_waiting_on_it_has_the_other_flags() {
    let dir = TempDir::new("flags-one-look");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state"));
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(55)).unwrap();
    let role = dir.join("role.md");
    std::fs::write(&role, "x").unwrap();
    let flags = vec!["--append-system-prompt-file".to_string(), role.display().to_string(), "--add-dir".into(), "/w/lib".into()];
    give(55, Agent::Claude, flags.clone());

    let hold = super::check::tests::HOLD.lock().unwrap();
    let (a, b) = (later_op(55), later_op(55));
    assert_eq!(super::check::tests::running(), vec![(55, 2)], "one look, two starts waiting on it");
    let ((ja, unready), (jb, _)) = (job_of(&a), job_of(&b));
    assert_eq!(unready, "claude --add-dir /w/lib\r", "past the wait: only the file not looked for is out");
    let end = Instant::now() + Duration::from_secs(10);
    while ja.partial().is_none() {
        assert!(Instant::now() < end, "never offered a line");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(ja.partial().unwrap(), "claude --add-dir /w/lib\r");
    assert!(ja.poll().is_none() && jb.poll().is_none(), "the look hangs");
    drop(hold);

    let want = String::from_utf8(append(PtyCommand::new("claude"), &flags).to_bytes().unwrap()).unwrap();
    for j in [&ja, &jb] {
        while j.text().is_none() {
            assert!(Instant::now() < end, "the look never finished");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(j.text().unwrap(), want);
    }
    while !super::check::tests::running().is_empty() {
        assert!(Instant::now() < end, "the look never ended");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A start whose line would be over what one write may type is not
/// made at all, also when `$'...'` makes a control character four
/// bytes; nor is one wanting a placeholder that its run has nowhere.
#[test]
fn a_start_too_long_to_type_or_without_its_placeholder_is_not_made() {
    let dir = TempDir::new("flags-too-long");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state"));
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(56)).unwrap();
    let start = |sid| {
        let carry = for_start(Some(sid), Agent::Claude, None);
        let line = carry.append(PtyCommand::new("claude")).to_bytes().unwrap();
        carry.op(PtyOp::new("t.start").shell_line(4200, line, "start"))
    };
    give(56, Agent::Claude, vec!["--append-system-prompt".into(), "x".repeat(30_000)]);
    assert!(start(56).is_some(), "30 KB fits");
    give(56, Agent::Claude, vec!["--append-system-prompt".into(), "\u{1}".repeat(20_000)]);
    assert!(start(56).is_none(), "20 000 control characters are 80 KB typed");

    let role = dir.join("role.md").display().to_string();
    give(56, Agent::Claude, vec!["--append-system-prompt-file".into(), role, "--append-system-prompt".into(), "y".repeat(70_000)]);
    let carry = Carry::later(56, Agent::Claude, None);
    let line = carry.append(PtyCommand::new("claude")).to_bytes().unwrap();
    assert!(carry.op(PtyOp::new("t.start").shell_line(4200, line, "start")).is_none(), "the record bounds the line");

    let carry = Carry::later(56, Agent::Claude, None);
    assert!(carry.op(PtyOp::new("t.start").shell_line(4200, b"claude\r".to_vec(), "start")).is_none(), "no placeholder to fill");
}
