//! The Enter that copies a session to the new account, on a long
//! session: claude creates the copy at once and draws nothing until it
//! has written it, seconds later.  The switch judges that Enter on the
//! copy appearing, not on the pane drawing within 2 s (pane 437 on
//! 2026-12-10: a 3.6 MB session, copied and continued, ended "not
//! answered" 2 s after the Enter and the pane was unlocked mid-copy).

use std::sync::Arc;

use super::account_copy::{DOWN, ENTER, UP, copy_question, keys, owner_question};
use super::account_recorded::{recorded_copy, recorded_owner};
use super::*;
use crate::plugins::claudecode::switch_trust::CopyTrace;
use crate::plugins::claudecode::switch_trust::copy_trace::{CHUNK, COPY_SHOWS_WITHIN, READ_PER_CHECK};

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
    head_with(account, session, forked_from, 3000)
}

/// [`head`] with a first entry of `content` bytes of message: claude
/// puts the fork record last, after the message.
fn head_with(account: &str, session: &str, forked_from: Option<&str>, content: usize) -> String {
    let route = format!("{{\"type\":\"api-request-route\",\"provider\":\"anthropic\",\"sessionId\":\"{session}\"}}\n");
    let fork = forked_from.map_or(String::new(), |s| format!(",\"forkedFrom\":{{\"sessionId\":\"{s}\",\"messageUuid\":\"m\"}}"));
    let first = format!("{{\"parentUuid\":null,\"type\":\"system\",\"content\":\"{}\",\"sessionId\":\"{session}\"{fork}}}\n", "x".repeat(content));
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

/// Pane 437's own screens, its question at the foot of a full screen:
/// the Enter on "Continue" draws nothing for 3 s while the copy is
/// written, and the switch still reaches the conversation.
#[test]
fn switch_account_copy_slow_the_recorded_screens_are_answered() {
    let f = Fixture::new("copyrec", &[4, 6]);
    let dir = transcripts(&f);
    let copy = writes_copy(&dir);
    let sure = move || Question { yes_takes: 3_000, on_yes: Some(copy), ..recorded_copy() };
    let ran = run_dialogs(op_with(&f, trace(&dir)), CLAUDE, move || vec![recorded_owner(0), sure()]);
    reached_the_conversation(&ran);
    assert_eq!(ran.keys, keys(&[DOWN, DOWN, ENTER, UP, ENTER]), "{:?}", ran.logs);
    assert_eq!(ran.freed.as_ref().map(|f| f.end), Some(BusyEnd::Done));
    assert!(after_last_key(&ran) >= 3_000, "ended {} ms after the Enter", after_last_key(&ran));
    assert!(!ran.logs.iter().any(|l| l.contains("answer it in the pane")), "{:?}", ran.logs);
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

/// A session whose first message is larger than the head read at once
/// (a pasted log, an image): the copy's fork record, last on that line,
/// lies past it.  The copy is still found once its first entry is
/// whole, and not while it is being written or when it was forked from
/// another session that the message only quotes.
#[test]
fn switch_account_copy_slow_a_first_message_past_the_head_is_still_the_copy() {
    let f = Fixture::new("copybig", &[4, 6]);
    let dir = f.root.join("projects/-work-big");
    std::fs::create_dir_all(&dir).unwrap();
    let trace = trace(&dir);
    for size in [300 * 1024, 3 * 1024 * 1024] {
        trace.arm();
        let path = dir.join(format!("big-{size}.jsonl"));
        let whole = format!("{}{}", head_with(OWNER, "big", Some("u-1"), size), "{\"type\":\"user\"}\n".repeat(50));
        let fork = whole.find("\"forkedFrom\"").unwrap();
        std::fs::write(&path, &whole[..fork + 20]).unwrap();
        assert!(!trace.taken(), "{size}: the first entry not yet whole");
        let quoted = whole.replacen(
            r#","forkedFrom":{"sessionId":"u-1""#,
            r#","note":"\"forkedFrom\":{\"sessionId\":\"u-1\"}","forkedFrom":{"sessionId":"u-9""#,
            1,
        );
        let other = dir.join(format!("quoted-{size}.jsonl"));
        std::fs::write(&other, quoted).unwrap();
        assert!(!trace.taken(), "{size}: forked from u-9, u-1 only quoted in a string");
        std::fs::write(&path, &whole).unwrap();
        assert!(trace.taken(), "{size}: the copy, its first entry whole");
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_file(&other).unwrap();
    }
}

/// The switch checks for the copy on every wake of the shell's main
/// loop: a new transcript that is not the copy, its first entry 30 MB,
/// is read once across many checks, not from the start on each.
#[test]
fn switch_account_copy_slow_a_large_transcript_is_read_once() {
    let f = Fixture::new("copyonce", &[4, 6]);
    let dir = f.root.join("projects/-work-once");
    std::fs::create_dir_all(&dir).unwrap();
    let trace = trace(&dir);
    for forked_from in [Some("u-9"), None] {
        trace.arm();
        let path = dir.join("big.jsonl");
        let body = format!("{}{}", head_with(OWNER, "big", forked_from, 30 * 1024 * 1024), "{\"type\":\"user\"}\n".repeat(50));
        std::fs::write(&path, &body).unwrap();
        for _ in 0..40 {
            assert!(!trace.taken(), "{forked_from:?}: not the copy");
        }
        let read = trace.bytes_read();
        assert!((30 * 1024 * 1024..=body.len() as u64).contains(&read), "{forked_from:?}: {read} bytes read of {}", body.len());
        std::fs::remove_file(&path).unwrap();
    }
}

/// The fork record need not be the long first entry's last member: when
/// that entry's tail does not name it, the entry after it does.
#[test]
fn switch_account_copy_slow_a_fork_record_not_last_is_found_on_the_next_line() {
    let f = Fixture::new("copyorder", &[4, 6]);
    let dir = f.root.join("projects/-work-order");
    std::fs::create_dir_all(&dir).unwrap();
    let trace = trace(&dir);
    trace.arm();
    let first = format!(
        "{}{{\"type\":\"api-request-route\",\"sessionId\":\"c\"}}\n{{\"parentUuid\":null,\"forkedFrom\":{{\"sessionId\":\"u-1\",\"messageUuid\":\"m\"}},\"content\":\"{}\",\"sessionId\":\"c\"}}\n",
        owner_line(OWNER, "c"),
        "x".repeat(400 * 1024),
    );
    let path = dir.join("c.jsonl");
    std::fs::write(&path, &first).unwrap();
    assert!(!trace.taken(), "the long entry's tail does not name the fork, and no entry after it yet");
    let next = "{\"type\":\"user\",\"sessionId\":\"c\",\"forkedFrom\":{\"sessionId\":\"u-1\",\"messageUuid\":\"m2\"},\"uuid\":\"n\"}\n";
    std::fs::write(&path, format!("{first}{next}")).unwrap();
    assert!(trace.taken(), "the next entry names the fork");
}

/// A copy written in pieces, a check after each: found once its first
/// entry is whole, with each byte read once.
#[test]
fn switch_account_copy_slow_a_copy_written_in_pieces_is_found_when_whole() {
    use std::io::Write;
    let f = Fixture::new("copypieces", &[4, 6]);
    let dir = f.root.join("projects/-work-pieces");
    std::fs::create_dir_all(&dir).unwrap();
    let trace = trace(&dir);
    trace.arm();
    let body = head_with(OWNER, "p", Some("u-1"), 1024 * 1024);
    let path = dir.join("p.jsonl");
    let mut file = std::fs::File::create(&path).unwrap();
    let piece = body.len() / 7 + 1;
    for (i, part) in body.as_bytes().chunks(piece).enumerate() {
        assert!(!trace.taken(), "piece {i}: not whole yet");
        file.write_all(part).unwrap();
    }
    assert!(trace.taken(), "the first entry whole");
    let read = trace.bytes_read();
    assert!((1024 * 1024..=body.len() as u64).contains(&read), "{read} bytes read of {}", body.len());
}

/// The same through the switch, on the two paths that go by the copy:
/// the pane silent past the copy's bound, and the question kept up
/// while the copy is written.  Both reach the conversation.
#[test]
fn switch_account_copy_slow_a_copy_with_a_large_first_message_is_taken() {
    let f = Fixture::new("copybigrun", &[4, 6]);
    let dir = transcripts(&f);
    let path = dir.join("c-2.jsonl");
    let copy: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        let body = format!("{}{}", head_with(OWNER, "c-2", Some("u-1"), 400 * 1024), "{\"type\":\"user\"}\n".repeat(2000));
        std::fs::write(&path, body).unwrap();
    });
    let silent = COPY_SHOWS_WITHIN.as_millis() as u64 + 5_000;
    let lingers = Question { linger: Some(5_000), on_yes: Some(copy.clone()), ..copy_question(EMAIL) };
    for asked in [slow_copy(silent, Some(copy)), lingers] {
        let _ = std::fs::remove_file(dir.join("c-2.jsonl"));
        let ran = run_dialogs(op_with(&f, trace(&dir)), CLAUDE, move || vec![owner_question(EMAIL), asked]);
        reached_the_conversation(&ran);
        assert_eq!(ran.freed.as_ref().map(|f| f.end), Some(BusyEnd::Done), "{:?}", ran.logs);
        assert!(!ran.logs.iter().any(|l| l.contains("not answered") || l.contains("again")), "{:?}", ran.logs);
    }
}

/// Sixteen new sessions on the new account, none forked, hold every
/// slot for transcripts read on: the copy, after them in name order, is
/// not read until one of them settles or is deleted.
#[test]
fn switch_account_copy_slow_sixteen_open_transcripts_hold_the_copy_back() {
    let f = Fixture::new("copycap", &[4, 6]);
    for frees in ["settles", "deleted"] {
        let dir = f.root.join(format!("projects/-work-cap-{frees}"));
        std::fs::create_dir_all(&dir).unwrap();
        let trace = trace(&dir);
        trace.arm();
        for i in 0..16 {
            std::fs::write(dir.join(format!("a-{i:02}.jsonl")), head(OWNER, &format!("a-{i:02}"), None)).unwrap();
        }
        std::fs::write(dir.join("z-copy.jsonl"), head(OWNER, "z-copy", Some("u-1"))).unwrap();
        for _ in 0..3 {
            assert!(!trace.taken(), "{frees}: sixteen open, the copy not read");
        }
        let first = dir.join("a-00.jsonl");
        if frees == "settles" {
            let next = "{\"type\":\"user\",\"forkedFrom\":{\"sessionId\":\"u-9\",\"messageUuid\":\"m\"}}\n";
            let mut file = std::fs::OpenOptions::new().append(true).open(&first).unwrap();
            std::io::Write::write_all(&mut file, next.as_bytes()).unwrap();
        } else {
            std::fs::remove_file(&first).unwrap();
        }
        assert!(trace.taken(), "{frees}: a slot freed, the copy found");
    }
}

/// A new transcript cut short and written again is judged on what it
/// holds now, not on where the last check stopped.
#[test]
fn switch_account_copy_slow_a_transcript_rewritten_shorter_is_read_anew() {
    let f = Fixture::new("copyshort", &[4, 6]);
    let dir = f.root.join("projects/-work-short");
    std::fs::create_dir_all(&dir).unwrap();
    let trace = trace(&dir);
    trace.arm();
    let path = dir.join("c.jsonl");
    let long = head_with(OWNER, "c", Some("u-1"), 20 * 1024);
    std::fs::write(&path, &long[..long.len() - 100]).unwrap();
    assert!(!trace.taken(), "the first entry not yet whole");
    let short = head(OWNER, "c", Some("u-1"));
    assert!(short.len() + 1000 < long.len());
    std::fs::write(&path, &short).unwrap();
    assert!(trace.taken(), "the shorter file read from its start");
}

/// One check reads at most its share: a copy whose first entry is
/// 30 MB is found over several checks, none reading past the share by
/// more than one chunk.
#[test]
fn switch_account_copy_slow_one_check_reads_at_most_its_share() {
    let f = Fixture::new("copyshare", &[4, 6]);
    let dir = f.root.join("projects/-work-share");
    std::fs::create_dir_all(&dir).unwrap();
    let trace = trace(&dir);
    trace.arm();
    let body = head_with(OWNER, "c", Some("u-1"), 30 * 1024 * 1024);
    std::fs::write(dir.join("c.jsonl"), &body).unwrap();
    let mut checks = 0;
    let mut before = 0;
    loop {
        checks += 1;
        let taken = trace.taken();
        let read = trace.bytes_read();
        assert!(read - before <= READ_PER_CHECK + CHUNK as u64, "check {checks}: {} bytes read", read - before);
        before = read;
        if taken {
            break;
        }
        assert!(checks < 40, "not found after {checks} checks, {read} bytes read");
    }
    assert!(checks > 1, "found in one check");
    assert_eq!(before, body.len() as u64, "each byte read once");
}
