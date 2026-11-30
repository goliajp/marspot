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
    assert_eq!(job.settle(), Err(Some("claude --add-dir /w/lib\r".to_string())));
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
/// look: the start goes without flags, and the claude it starts with
/// none does not wipe the record.
#[test]
fn a_start_typed_without_flags_for_a_line_too_long_leaves_the_record_alone() {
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
    let long = vec!["--append-system-prompt".to_string(), "y".repeat(70_000)];
    note(&claude_at(59, 5, argv(&long)), Agent::Claude, front);
    assert_eq!(of(59, Agent::Claude), long);
    drop(hold);

    until("the queued look never finished", end, || queued.text().is_some());
    assert_eq!(queued.text().unwrap(), "claude\r", "too long: typed without its flags");
    note(&claude_at(59, 6, argv(&[])), Agent::Claude, front);
    assert_eq!(of(59, Agent::Claude), long, "the start without flags was marspot's");
}
