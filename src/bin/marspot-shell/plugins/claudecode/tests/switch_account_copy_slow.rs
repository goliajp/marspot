//! The Enter that copies a session to the new account, on a long
//! session: claude creates the copy at once and draws nothing until it
//! has written it, seconds later.  The switch judges that Enter on the
//! copy appearing, not on the pane drawing within 2 s (pane 437 on
//! 2026-12-10: a 3.6 MB session, copied and continued, ended "not
//! answered" 2 s after the Enter and the pane was unlocked mid-copy).

use std::sync::Arc;

use super::account_copy::{DOWN, ENTER, UP, copy_question, keys, owner_question};
use super::*;
use crate::plugins::claudecode::switch_trust::CopyTrace;
use crate::plugins::claudecode::switch_trust::copy_trace::COPY_SHOWS_WITHIN;

const EMAIL: &str = "doracawl@golia.jp";
const OWNER: &str = "acct-of-p4";

/// The project's transcript folder, holding the session being moved.
fn transcripts(f: &Fixture) -> PathBuf {
    let dir = f.root.join("projects/-work-muji");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("u-1.jsonl"), owner_line("acct-of-p6", "u-1")).unwrap();
    dir
}

fn owner_line(account: &str, session: &str) -> String {
    format!("{{\"type\":\"session-owner\",\"accountUuid\":\"{account}\",\"organizationUuid\":\"o\",\"via\":\"login\",\"sessionId\":\"{session}\"}}\n")
}

/// The head of a transcript as claude writes it: the owner record, the
/// route record, then the first entry, which in a copy names the
/// session it was forked from (`None`: a session started fresh).
fn head(account: &str, session: &str, forked_from: Option<&str>) -> String {
    let route = format!("{{\"type\":\"api-request-route\",\"provider\":\"anthropic\",\"sessionId\":\"{session}\"}}\n");
    let fork = forked_from.map_or(String::new(), |s| format!(",\"forkedFrom\":{{\"sessionId\":\"{s}\",\"messageUuid\":\"m\"}}"));
    let first = format!("{{\"parentUuid\":null,\"type\":\"system\",\"content\":\"{}\",\"sessionId\":\"{session}\"{fork}}}\n", "x".repeat(3000));
    format!("{}{route}{first}", owner_line(account, session))
}

fn trace(dir: &Path) -> CopyTrace {
    CopyTrace::new(dir.to_path_buf(), OWNER.into(), "u-1".into())
}

fn op_with(f: &Fixture, copy: CopyTrace) -> pty_op::PtyOp {
    let op = profile_cycle_op(None, "u-1", true, 4, fid(4242), None, SHELL, Some(&f.dir), &known(), 1).expect("cycle");
    switch_trust::arm(op, Before { home: f.home.clone(), to: 4, dir: f.dir.clone(), bypass: false }, Some(copy))
}

/// The confirmation whose Enter on "Continue" is taken `silent` ms
/// later, `on_yes` run the moment it lands.
fn slow_copy(silent: u64, on_yes: Option<Arc<dyn Fn() + Send + Sync>>) -> Question {
    Question { yes_takes: silent, on_yes, ..copy_question(EMAIL) }
}

/// A transcript written as claude writes it, the session after its head.
fn writes(dir: &Path, account: &'static str, forked_from: Option<&'static str>) -> Arc<dyn Fn() + Send + Sync> {
    let path = dir.join("c-2.jsonl");
    Arc::new(move || {
        let body = format!("{}{}", head(account, "c-2", forked_from), "{\"type\":\"user\"}\n".repeat(2000));
        std::fs::write(&path, body).unwrap();
    })
}

/// This session's copy for the new account.
fn writes_copy(dir: &Path) -> Arc<dyn Fn() + Send + Sync> {
    writes(dir, OWNER, Some("u-1"))
}

fn after_last_key(ran: &DialogRan) -> u64 {
    ran.ended_ms - ran.last_key_ms.expect("a key went in")
}

fn failed_unlocked(ran: &DialogRan) -> &str {
    let Some(OpOutcome::Failed { label: "first_frame", err, .. }) = &ran.outcome else {
        panic!("{:?} {:?}", ran.outcome, ran.logs);
    };
    assert!(err.contains("not answered") && err.contains("no copy of the session") && err.contains("answer it in the pane"), "{err}");
    assert_eq!(ran.keys, keys(&[DOWN, DOWN, ENTER, UP, ENTER]), "{:?}", ran.logs);
    assert!(ran.locked);
    let freed = ran.freed.as_ref().expect("the lock came off");
    assert_eq!((freed.end, &freed.detail), (BusyEnd::Failed, err));
    err
}

/// Six silent seconds after the Enter, the copy there from the start:
/// the switch waits them out locked and reaches the conversation.
#[test]
fn switch_account_copy_slow_a_silent_copy_that_appears_is_taken() {
    let f = Fixture::new("copyslow", &[4, 6]);
    let dir = transcripts(&f);
    let copy = writes_copy(&dir);
    let ran = run_dialogs(op_with(&f, trace(&dir)), CLAUDE, move || vec![owner_question(EMAIL), slow_copy(6_000, Some(copy))]);
    reached_the_conversation(&ran);
    assert_eq!(ran.keys, keys(&[DOWN, DOWN, ENTER, UP, ENTER]), "{:?}", ran.logs);
    assert!(ran.locked, "under the switch's lock");
    assert_eq!(ran.freed.as_ref().map(|f| f.end), Some(BusyEnd::Done));
    assert!(after_last_key(&ran) >= 6_000, "the lock held through the copy: ended {} ms after the Enter", after_last_key(&ran));
    let taken = ran.logs.iter().filter(|l| l.starts_with("cc.profile_cycle.dialog ") && l.contains(": taken, copy of the session")).count();
    assert_eq!(taken, 1, "{:?}", ran.logs);
    assert!(!ran.logs.iter().any(|l| l.contains("not answered")), "{:?}", ran.logs);
}

/// Claude draws the copy question once more as it takes the Enter and
/// keeps it up 5 s while it writes the copy: with the copy there, that
/// is not the question asked again, and the switch waits locked for the
/// conversation.
#[test]
fn switch_account_copy_slow_the_question_up_while_its_copy_is_written_is_waited_out() {
    let f = Fixture::new("copylinger", &[4, 6]);
    let dir = transcripts(&f);
    let copy = writes_copy(&dir);
    let lingers = move || Question { linger: Some(5_000), on_yes: Some(copy), ..copy_question(EMAIL) };
    let ran = run_dialogs(op_with(&f, trace(&dir)), CLAUDE, move || vec![owner_question(EMAIL), lingers()]);
    reached_the_conversation(&ran);
    assert_eq!(ran.keys, keys(&[DOWN, DOWN, ENTER, UP, ENTER]), "{:?}", ran.logs);
    assert!(ran.locked, "under the switch's lock");
    assert_eq!(ran.freed.as_ref().map(|f| f.end), Some(BusyEnd::Done));
    assert!(after_last_key(&ran) >= 5_000, "ended {} ms after the Enter", after_last_key(&ran));
    assert!(!ran.logs.iter().any(|l| l.contains("again")), "{:?}", ran.logs);
}

/// No copy appears, or only a transcript that is not this session's
/// copy: one for another account, or another pane's new session on the
/// new account in the same project.  The Enter was not taken: the
/// switch ends failed once the bound has passed, not at 2 s and not at
/// the first frame's deadline, with the note on the card and the pane
/// unlocked.
#[test]
fn switch_account_copy_slow_no_copy_within_the_bound_fails_and_unlocks() {
    let f = Fixture::new("copynone", &[4, 6]);
    let dir = transcripts(&f);
    let others = [writes(&dir, "acct-of-someone-else", Some("u-1")), writes(&dir, OWNER, None), writes(&dir, OWNER, Some("u-9"))];
    for on_yes in std::iter::once(None).chain(others.into_iter().map(Some)) {
        let _ = std::fs::remove_file(dir.join("c-2.jsonl"));
        let ran = run_dialogs(op_with(&f, trace(&dir)), CLAUDE, move || vec![owner_question(EMAIL), slow_copy(60_000, on_yes)]);
        failed_unlocked(&ran);
        let waited = after_last_key(&ran);
        let bound = COPY_SHOWS_WITHIN.as_millis() as u64;
        assert!((bound..=bound + 1_000).contains(&waited), "ended {waited} ms after the Enter");
    }
}

/// The Enter goes in some 20 s into the first frame's 30 s wait, so the
/// deadline comes before the copy's own bound: with no copy and nothing
/// drawn since the key, the switch ends failed at the deadline with the
/// note, not as a first frame drawn late with the question still up.
#[test]
fn switch_account_copy_slow_the_deadline_before_the_bound_fails_and_unlocks() {
    let f = Fixture::new("copylate", &[4, 6]);
    let dir = transcripts(&f);
    // the wait for the terminal gives up after 3 s, so the deadline is
    // at most 33 s after the program comes up, the bound 35 s and more
    let late = || Question { appears: 20_000, ..owner_question(EMAIL) };
    let ran = run_dialogs(op_with(&f, trace(&dir)), CLAUDE, move || vec![late(), slow_copy(60_000, None)]);
    let err = failed_unlocked(&ran);
    assert!(err.contains("by the step's deadline"), "{err}");
    let waited = after_last_key(&ran);
    assert!(waited < COPY_SHOWS_WITHIN.as_millis() as u64, "ended {waited} ms after the Enter, at the deadline");
}

/// The trace of a move: the folder under the new profile named as the
/// session's own, the owner from the new profile's login; a transcript
/// there before the Enter, one without the owner record first, or one
/// not forked from this session is not the copy.
#[test]
fn switch_account_copy_slow_the_trace_reads_the_new_profiles_folder_and_owner() {
    let f = Fixture::new("copytrace", &[4, 6]);
    let old = f.root.join("old-config");
    std::fs::create_dir_all(old.join("projects/-work-muji")).unwrap();
    std::fs::write(old.join("projects/-work-muji/u-1.jsonl"), "{}\n").unwrap();
    assert!(CopyTrace::of(&f.home, 4, &old, "u-1").is_none(), "the new profile's account not known: no trace");
    let config = config_of(&f.home, 4);
    let login = format!("{{\"oauthAccount\": {{\"accountUuid\": \"{OWNER}\", \"emailAddress\": \"{EMAIL}\"}}, \"x\": 1}}");
    std::fs::write(&config, login).unwrap();
    assert!(CopyTrace::of(&f.home, 4, &old, "no-such-session").is_none());
    let trace = CopyTrace::of(&f.home, 4, &old, "u-1").expect("the session's transcript is found");
    let dir = f.home.join(".claude-profile-4/projects/-work-muji");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("before.jsonl"), head(OWNER, "before", Some("u-1"))).unwrap();
    assert!(!trace.taken(), "not armed: no Enter went in");
    trace.arm();
    assert!(!trace.taken(), "a transcript there before the Enter is not the copy");
    std::fs::write(dir.join("other.jsonl"), head("acct-of-p6", "other", Some("u-1"))).unwrap();
    std::fs::write(dir.join("late.jsonl"), format!("{{\"type\":\"user\"}}\n{}", head(OWNER, "late", Some("u-1")))).unwrap();
    std::fs::write(dir.join("fresh.jsonl"), head(OWNER, "fresh", None)).unwrap();
    std::fs::write(dir.join("fork.jsonl"), head(OWNER, "fork", Some("u-9"))).unwrap();
    std::fs::write(dir.join("half.jsonl"), head(OWNER, "half", Some("u-1")).trim_end()).unwrap();
    assert!(!trace.taken(), "another owner, the record not first, not forked from u-1, or the fork line not yet whole");
    std::fs::write(dir.join("copy.jsonl"), head(OWNER, "copy", Some("u-1"))).unwrap();
    assert!(trace.taken());
}
