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
use crate::plugins::pty_op::{PtyCommand, PtyOp, Step, StepKind};

fn w(s: &str) -> Vec<String> {
    s.split_whitespace().map(String::from).collect()
}

/// Pane `sid` with its shell (pid 2) running claude as `pid` with `argv`.
fn claude_at(sid: u64, pid: i32, argv: Vec<String>) -> Observation {
    let argv: Arc<[String]> = argv.into();
    Observation::from_parts(
        Instant::now(),
        ProcTable::from_rows(vec![row(2, 1, "zsh"), row(pid, 2, "claude")]),
        vec![(entry(sid, 0, 2), true)],
        move |r| (r.pid == pid).then(|| Arc::clone(&argv)),
    )
}

fn front(s: &Session) -> Option<&Proc> {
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
    let rows = vec![Row { sid: 52, agent: Agent::Claude, source: Source::Given, words: words.clone() }];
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
        "claude --append-system-prompt $'be brief.\\nsay little,\\tit\\'s \\\\ fine' --add-dir '/Users/x/Dora'\\''s notes'\r",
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
    let op = carry.op(PtyOp::new("t.start").step(Step::settle(Duration::from_millis(1)).named("before")).shell_line(4200, line, "start"));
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
