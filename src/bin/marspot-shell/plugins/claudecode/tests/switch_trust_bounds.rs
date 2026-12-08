//! The bounds of the switch's trust answers: how soon a key that draws
//! nothing ends it, how long a dialog must stay up after its Enter to
//! count as asked again, and the temp files a carry clears.

use marspot::shell_proto::BusyEnd;

use super::*;
use crate::plugins::claudecode::switch_trust::Carried;
use crate::plugins::pty_op::tests::quiet_tests::dialog_drive::{Then, run_dialogs_then};

/// Ms from the run's last key to its end.
fn after_last_key(ran: &DialogRan) -> u64 {
    ran.ended_ms - ran.last_key_ms.expect("a key went in")
}

/// A key that draws nothing (claude took none, or it never arrived)
/// ends the switch within the short bound, not at the first frame's
/// 30 s deadline: not answered, the note on the card, the pane unlocked.
#[test]
fn switch_trust_a_key_that_draws_nothing_ends_the_switch_at_once() {
    let f = Fixture::new("deaf", &[6]);
    let dir = f.dir.clone();
    let ran = run_dialogs(f.op(false), CLAUDE, move || vec![Question { deaf: true, ..trust_question(&dir) }]);
    let Some(OpOutcome::Failed { label: "first_frame", err, .. }) = &ran.outcome else {
        panic!("{:?} {:?}", ran.outcome, ran.logs);
    };
    assert!(err.contains("not answered") && err.contains("answer it in the pane"), "{err}");
    assert_eq!(ran.keys, vec![b"\r".to_vec()], "{:?}", ran.logs);
    assert!(after_last_key(&ran) <= 2_500, "ended {} ms after the key", after_last_key(&ran));
    let freed = ran.freed.as_ref().expect("the lock came off");
    assert_eq!((freed.end, &freed.detail), (BusyEnd::Failed, err));
}

/// The dialog drawn once more after its Enter and gone 700 ms later is
/// the answer landing, not the question asked again.
#[test]
fn switch_trust_a_dialog_redrawn_once_after_its_enter_is_not_asked_again() {
    let f = Fixture::new("linger", &[6]);
    let dir = f.dir.clone();
    let ran = run_dialogs(f.op(false), CLAUDE, move || vec![Question { linger: Some(700), ..trust_question(&dir) }]);
    reached_the_conversation(&ran);
    assert_eq!(ran.keys, vec![b"\r".to_vec()], "{:?}", ran.logs);
}

/// The dialog still up 3 s after its Enter is asked again: the switch
/// ends with the note then, and presses nothing more.
#[test]
fn switch_trust_a_dialog_still_up_after_its_enter_is_left() {
    let f = Fixture::new("again", &[6]);
    let dir = f.dir.clone();
    let ran = run_dialogs(f.op(false), CLAUDE, move || vec![Question { linger: Some(u64::MAX), ..trust_question(&dir) }]);
    let Some(OpOutcome::Failed { label: "first_frame", err, .. }) = &ran.outcome else {
        panic!("{:?} {:?}", ran.outcome, ran.logs);
    };
    assert!(err.contains("again"), "{err}");
    assert_eq!(ran.keys, vec![b"\r".to_vec()], "{:?}", ran.logs);
    let waited = after_last_key(&ran);
    assert!((3_000..=4_000).contains(&waited), "ended {waited} ms after the Enter");
    assert_eq!(ran.freed.as_ref().map(|f| f.end), Some(BusyEnd::Failed));
}

/// Dialogs as claude draws them, each over the first frame's 2 KB
/// floor, and a claude that takes 1.4 s to draw what follows its trust
/// Enter: the trust dialog stays up, still, past the first frame's
/// 1.5 s of quiet, but a key less than 2 s old has not been drawn yet,
/// so no first frame is taken from the dialog and the bypass question
/// after it is answered too.
#[test]
fn switch_trust_a_slow_answer_to_a_large_dialog_is_not_a_first_frame() {
    let f = Fixture::new("slow", &[6]);
    let dir = f.dir.clone();
    let ran = run_dialogs(f.op(true), CLAUDE, move || {
        vec![Question { bytes: 2600, takes: 1_400, ..trust_question(&dir) }, Question { bytes: 2600, ..bypass_question() }]
    });
    reached_the_conversation(&ran);
    assert_eq!(ran.keys, vec![b"\r".to_vec(), b"\x1b[B".to_vec(), b"\r".to_vec()], "{:?}", ran.logs);
    assert_eq!(ran.freed.as_ref().map(|f| f.end), Some(BusyEnd::Done));
}

/// The dialog drawn once more after its Enter asks for a second look in
/// 3 s; the conversation that follows never goes still (its spinner
/// runs, its input box up).  The wait is held only until that look is
/// due, then ends on the input box, not at the 30 s watchdog.
#[test]
fn switch_trust_a_look_again_holds_the_wait_only_until_it_is_due() {
    let f = Fixture::new("spinner", &[6]);
    let dir = f.dir.clone();
    let ran = run_dialogs_then(f.op(false), CLAUDE, Then::Ticks, move || {
        vec![Question { linger: Some(700), ..trust_question(&dir) }]
    });
    assert_eq!(ran.outcome, Some(OpOutcome::Done), "{:?}", ran.logs);
    assert_eq!(ran.keys, vec![b"\r".to_vec()], "{:?}", ran.logs);
    let waited = after_last_key(&ran);
    assert!(waited <= 5_000, "ended {waited} ms after the Enter");
}

/// A dialog over the first frame's 2 KB floor, drawn while the first
/// frame's wait is already sampling the pane (the fake pane's terminal
/// never declares itself, so the wait before it gives up at 3 s), whose
/// Enter claude takes 2.5 s to draw.  Meanwhile it rewrites its status
/// line in place twice (60 B each, 200-250 ms apart, the first 1-1.4 s
/// after the key) and nothing else: after the second the pane pauses
/// for longer than a status line tick needs, with the dialog still up
/// and under 256 B drawn over the first frame's 1.5 s.  The screen
/// since the key has not been read yet, so no first frame is taken
/// from the dialog: the switch waits for claude to answer and reaches
/// the conversation.
///
/// One fixture for every run, its profile already trusting the folder
/// (the key lost again, as claude asks all the same): the carry then
/// only reads.  A fixture built, carried into with a synced write and
/// removed per run made the sweep's time that of the runner's disk,
/// past a minute on a busy one.
#[test]
fn switch_trust_a_status_line_rewrite_after_a_key_is_not_a_first_frame() {
    let (mut off, mut runs) = (Vec::new(), 0);
    let f = Fixture::new("tick", &[4, 6]);
    for appears in (4_600..=5_000).step_by(100) {
        for first in (1_000..=1_400).step_by(25) {
            for gap in (200..=250).step_by(10) {
                runs += 1;
                let dir = f.dir.clone();
                let status = vec![(first, 60), (first + gap, 60)];
                let ran = run_dialogs(f.op(false), CLAUDE, move || {
                    vec![Question { bytes: 2600, takes: 2_500, status, appears, ..trust_question(&dir) }]
                });
                if ran.outcome != Some(OpOutcome::Done) || (ran.open, ran.refused) != (0, false) || ran.keys != [b"\r".to_vec()] {
                    let quiet: Vec<&String> = ran.logs.iter().filter(|l| l.contains(".quiet")).collect();
                    off.push(format!("{appears}/{first}/{gap}: {:?} open={} keys={:?} {quiet:?}", ran.outcome, ran.open, ran.keys));
                }
            }
        }
    }
    assert!(off.is_empty(), "{} of {runs} runs ended off the conversation:\n{}", off.len(), off.join("\n"));
}

/// A temp file a write left behind (the writer died before its rename)
/// is cleared at the next switch into that profile: one of a process
/// that is gone, and one under this process's own pid that no carry of
/// it is writing, in the numbered names and in the plain `<pid>` ones
/// earlier builds wrote.  A living process's file (the parent's here),
/// one a carry of this process is writing now, and every name off the
/// pattern, stay.
#[test]
fn switch_trust_temp_files_left_behind_are_cleared_at_the_next_switch() {
    let f = Fixture::new("stale", &[6]);
    let profile = f.home.join(".claude-profile-4");
    let mut child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
    child.wait().unwrap();
    let (gone, me, parent) = (child.id(), std::process::id(), std::os::unix::process::parent_id());
    let name = |rest: String| profile.join(format!(".claude.json.marspot-{rest}.tmp"));
    let writing = switch_trust::TmpName::new();
    let stale = [name(format!("{gone}")), name(format!("{me}")), name(format!("{gone}-3")), name(format!("{me}-{}", u64::MAX))];
    let kept = [
        profile.join(writing.file()),
        name(format!("{parent}")),
        name(format!("{parent}-1")),
        name("12x".into()),
        name(String::new()),
        name(format!("{gone}-")),
        name("-3".into()),
        name(format!("{gone}-3x")),
        name(format!("{gone}-3-4")),
        profile.join(".claude.json.other.tmp"),
        profile.join(format!(".claude.json.marspot-{gone}.tmp.bak")),
    ];
    for p in stale.iter().chain(&kept) {
        std::fs::write(p, "{}").unwrap();
    }
    assert_eq!(switch_trust::carry(&config_of(&f.home, 4), &f.dir), Ok(Carried::Written));
    for p in &stale {
        assert!(!p.exists(), "{} left", p.display());
    }
    for p in &kept {
        assert!(p.exists(), "{} removed", p.display());
    }
    // its carry over, the file is one left behind like any other
    drop(writing);
    assert_eq!(switch_trust::carry(&config_of(&f.home, 4), &f.dir), Ok(Carried::Already));
    assert!(!kept[0].exists(), "{} left", kept[0].display());
}

/// Carries on several threads at once, into configs side by side in one
/// directory: none takes another's temp file for one left behind, and
/// none collides with another's name.
#[test]
fn switch_trust_carries_at_once_in_one_directory_all_land() {
    use std::sync::{Arc, Barrier};
    let f = Fixture::new("together", &[6]);
    let text = f.config(4);
    let profile = f.home.join(".claude-profile-4");
    let (threads, rounds) = (8, 25);
    let start = Arc::new(Barrier::new(threads));
    let workers: Vec<_> = (0..threads)
        .map(|i| {
            let (start, text, dir) = (Arc::clone(&start), text.clone(), f.dir.clone());
            let config = profile.join(format!("config-{i}.json"));
            std::thread::spawn(move || {
                let mut failed = Vec::new();
                for _ in 0..rounds {
                    std::fs::write(&config, &text).unwrap();
                    start.wait();
                    match switch_trust::carry(&config, &dir) {
                        Ok(Carried::Written) => {}
                        other => failed.push(format!("{other:?}")),
                    }
                }
                failed
            })
        })
        .collect();
    let failed: Vec<String> = workers.into_iter().flat_map(|w| w.join().unwrap()).collect();
    assert!(failed.is_empty(), "{} of {} carries failed: {failed:?}", failed.len(), threads * rounds);
}
