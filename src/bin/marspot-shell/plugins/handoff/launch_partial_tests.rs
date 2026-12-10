//! A start typed with less than the pane's record, because its look for
//! files did not finish in time or its whole line was too long, is
//! marspot's own: the argv of the agent it started leaves the record as
//! it is.

use std::time::{Duration, Instant};

use marspot_term::test_env::{EnvGuard, TempDir};

use super::carry::{Carry, append};
use super::carry_tests::{claude_at, front, job_of, later_op, w};
use super::*;
use crate::plugins::pty_op::{PtyCommand, PtyOp};

fn until(what: &str, end: Instant, done: impl Fn() -> bool) {
    while !done() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Whether a start of pane `sid`'s claude is taken as marspot's own;
/// None while the table is not in memory.
fn started_for(sid: u64) -> Option<bool> {
    now(|t| t.started.contains_key(&(sid, Agent::Claude.key())))
}

fn argv(words: &[String]) -> Vec<String> {
    std::iter::once("claude".to_string()).chain(words.iter().cloned()).collect()
}

/// The look for a file hangs past the start's wait: the run types the
/// flags that need no look, the claude it starts does not shrink the
/// record, and once the disk answers again the next start carries the
/// file flag.
#[test]
fn a_start_that_went_on_before_its_look_finished_leaves_the_record_alone() {
    let dir = TempDir::new("flags-partial");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state"));
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(58)).unwrap();
    let role = dir.join("role.md");
    std::fs::write(&role, "x").unwrap();
    let flags = vec!["--append-system-prompt-file".to_string(), role.display().to_string(), "--add-dir".into(), "/w/lib".into()];
    give(58, Agent::Claude, flags.clone());
    let end = Instant::now() + Duration::from_secs(10);
    until("the table never loaded", end, || of_now(58, Agent::Claude).is_some());

    let hold = super::check::tests::HOLD.lock().unwrap();
    let (job, _) = job_of(&later_op(58));
    until("never offered a line", end, || job.partial().is_some());
    // what the run does past its wait: type what it has
    let Err(Some((line, typed))) = job.settle() else { panic!("an offer") };
    assert_eq!(line, "claude --add-dir /w/lib\r");
    typed();
    note(&claude_at(58, 4, argv(&w("--add-dir /w/lib"))), Agent::Claude, front);
    assert_eq!(of(58, Agent::Claude), flags, "marspot's own start leaves the record alone");
    let file = dir.join("state").join(FILE);
    let left = format!("58\tclaude\tleft\t--append-system-prompt-file\t{}\n", role.display());
    until("the file flag left out never written", end, || std::fs::read_to_string(&file).unwrap_or_default().contains(&left));

    drop(hold);
    until("the look never ended", end, || super::check::tests::running().is_empty());
    assert_eq!(of(58, Agent::Claude), flags, "the look finishing late leaves it too");
    let (next, _) = job_of(&later_op(58));
    until("the next look never finished", end, || next.text().is_some());
    let want = String::from_utf8(append(PtyCommand::new("claude"), &flags).to_bytes().unwrap()).unwrap();
    assert_eq!(next.text().unwrap(), want, "the next start carries the file flag");
    note(&claude_at(58, 5, argv(&flags)), Agent::Claude, front);
    assert_eq!(of(58, Agent::Claude), flags);
}

/// A record that grew too long to type while a start queued for its
/// look: the start goes with its mode alone, and the claude it starts
/// with only that does not wipe the record.
#[test]
fn a_start_typed_with_its_mode_alone_for_a_line_too_long_leaves_the_record_alone() {
    let dir = TempDir::new("flags-fit-none");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state"));
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(59)).unwrap();
    note(&claude_at(59, 4, argv(&w("--add-dir /w/a"))), Agent::Claude, front);
    let end = Instant::now() + Duration::from_secs(10);
    until("the table never loaded", end, || of_now(59, Agent::Claude).is_some_and(|r| !r.is_empty()));

    let hold = super::check::tests::HOLD.lock().unwrap();
    let (first, _) = job_of(&later_op(59));
    until("never offered a line", end, || first.partial().is_some());
    let carry = Carry::later(59, Agent::Claude, Some("/b"));
    let line = carry.append(PtyCommand::new("claude")).to_bytes().unwrap();
    let (queued, _) = job_of(&carry.op(PtyOp::new("t.start").shell_line(4200, line, "start")).expect("an op"));
    let long = vec!["--append-system-prompt".to_string(), "y".repeat(70_000), "--permission-mode".into(), "plan".into()];
    note(&claude_at(59, 5, argv(&long)), Agent::Claude, front);
    assert_eq!(of(59, Agent::Claude), long);
    drop(hold);

    until("the queued look never finished", end, || queued.text().is_some());
    assert_eq!(queued.text().unwrap(), "claude --permission-mode plan\r", "too long: typed with its mode only");
    assert_eq!(started_for(59), Some(false), "not taken as marspot's own until typed");
    let (_, typed) = queued.settle().ok().expect("the look's line");
    typed.expect("what to run once typed")();
    assert_eq!(started_for(59), Some(true));
    note(&claude_at(59, 6, argv(&w("--permission-mode plan"))), Agent::Claude, front);
    assert_eq!(of(59, Agent::Claude), long, "the start with its mode alone was marspot's");
}

/// The run of a start goes on past its look's wait, but the shell is
/// not at its prompt and nothing is typed: the record is not told of a
/// start, and the look finishing later neither writes the line nor
/// records a start.
#[test]
fn a_start_refused_by_the_shell_check_leaves_the_record_and_the_look_alone() {
    let dir = TempDir::new("flags-refused");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state"));
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(60)).unwrap();
    let role = dir.join("role.md");
    std::fs::write(&role, "x").unwrap();
    let flags = vec!["--append-system-prompt-file".to_string(), role.display().to_string(), "--add-dir".into(), "/w/lib".into()];
    give(60, Agent::Claude, flags.clone());
    let end = Instant::now() + Duration::from_secs(10);
    until("the table never loaded", end, || of_now(60, Agent::Claude).is_some());

    let hold = super::check::tests::HOLD.lock().unwrap();
    let mut op = later_op(60);
    let (job, _) = job_of(&op);
    until("never offered a line", end, || job.partial().is_some());
    // the look's wait and the line, without the prompt waits before it,
    // the line meant for a shell that a job holds the terminal from
    let start = op.index_of("start").unwrap();
    op.steps = vec![op.steps.remove(0), op.steps.remove(start - 1)];
    assert!(op.steps[1].at_shell.is_some());
    let (state, ops_env, host) = crate::plugins::pty_op::tests::setup();
    *state.not_shell.lock().unwrap() = true;
    let mut r = crate::plugins::pty_op::OpRunner::new(op, ops_env);
    crate::plugins::pty_op::tests::run(&mut r, &host, &state, 26_000);
    assert!(state.sent.lock().unwrap().is_empty(), "the line is not typed");
    let logs = host.logs.lock().unwrap().clone();
    assert!(logs.iter().any(|l| l.contains(".line_unready")) && logs.iter().any(|l| l.contains(".not_typed")), "{logs:?}");
    let file = dir.join("state").join(FILE);
    assert!(!std::fs::read_to_string(&file).unwrap_or_default().contains("\tleft\t"), "no start recorded");

    drop(hold);
    until("the look never ended", end, || super::check::tests::running().is_empty());
    assert_eq!(job.text(), None, "the refused run ended its job: the look's line does not count");
    assert_eq!(started_for(60), Some(false), "no start recorded for a line never typed");
    assert!(!std::fs::read_to_string(&file).unwrap_or_default().contains("\tleft\t"));
    assert_eq!(of(60, Agent::Claude), flags);
}

/// A start offered its line before the flags file was loaded types no
/// record flags, and taking it as marspot's own does not wipe what the
/// row on disk says the latest start left out.
#[test]
fn an_offer_made_before_the_table_loaded_keeps_what_the_row_left_out() {
    let dir = TempDir::new("flags-offer-unloaded");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state"));
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(61)).unwrap();
    let file = dir.join("state").join(FILE);
    let role = dir.join("gone.md").display().to_string();
    let left = format!("61\tclaude\tleft\t--append-system-prompt-file\t{role}\n");
    std::fs::write(&file, format!("61\tclaude\tgiven\t--append-system-prompt-file\t{role}\t--add-dir\t/w/lib\n{left}")).unwrap();
    assert_eq!(of_now(61, Agent::Claude), None, "not loaded yet");

    super::carry::on_typed(61, 61, Agent::Claude, None, Vec::new())();
    let end = Instant::now() + Duration::from_secs(10);
    until("the table never loaded", end, || of_now(61, Agent::Claude).is_some());
    assert!(std::fs::read_to_string(&file).unwrap().contains(&left), "what the row left out stands");
    super::carry::on_typed(61, 61, Agent::Claude, Some(&[]), Vec::new())();
    assert!(!std::fs::read_to_string(&file).unwrap().contains(&left), "a known record does say it");
}
