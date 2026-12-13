//! What a run does with the jobs it waits on.

use super::tests::{fid, run, setup};
use super::*;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};

/// A failed job ends the run before the steps after it — which is
/// what lets a script put a kill after it safely.
#[test]
fn a_failed_job_stops_the_run_before_the_kill() {
    let (state, env, host) = setup();
    state.alive.lock().unwrap().push(4242);
    let job = Job::new();
    let finished: Arc<Mutex<Option<OpOutcome>>> = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&finished);
    let op = PtyOp::new("test.job")
        .step(Step::await_job(Arc::clone(&job)))
        .step(Step::terminate(fid(4242), libc::SIGTERM));
    let mut r = OpRunner::new(op, env).on_finish(move |_, o| *sink.lock().unwrap() = Some(o.clone()));
    run(&mut r, &host, &state, 500);
    assert!(state.signals.lock().unwrap().is_empty(), "nothing is killed while the job runs");
    job.finish(Err("no history".into()));
    job.finish(Ok(None)); // a second report must not overwrite the first
    run(&mut r, &host, &state, 500);
    r.on_end(&host, EndReason::PluginRequested);
    assert!(state.signals.lock().unwrap().is_empty(), "and nothing after it fails");
    assert!(matches!(
        finished.lock().unwrap().as_ref(),
        Some(OpOutcome::Failed { label: "await_job", err, .. }) if err == "no history"
    ));
}

/// A job that succeeds lets the run go on.
#[test]
fn a_finished_job_lets_the_run_continue() {
    let (state, env, host) = setup();
    state.alive.lock().unwrap().push(4242);
    let job = Job::new();
    job.finish(Ok(None));
    let op = PtyOp::new("test.job")
        .step(Step::await_job(job))
        .step(Step::terminate(fid(4242), libc::SIGTERM));
    let mut r = OpRunner::new(op, env);
    run(&mut r, &host, &state, 100);
    assert_eq!(state.signals.lock().unwrap().first(), Some(&(4242, libc::SIGTERM)));
}

/// A job's text is pasted; no text ends the run there, so nothing
/// after it (the Enter that would submit it) is sent.
#[test]
fn a_job_s_text_is_pasted_and_no_text_stops_the_run() {
    let (state, env, host) = setup();
    let job = Job::new();
    job.finish(Ok(Some("the message".into())));
    let op = PtyOp::new("test.pj").step(Step::paste_job(job)).step(Step::send(b"\r".to_vec()));
    run(&mut OpRunner::new(op, env), &host, &state, 100);
    assert_eq!(*state.pasted.lock().unwrap(), vec!["the message".to_string()]);
    assert_eq!(state.sent.lock().unwrap().len(), 1);

    let (state, env, host) = setup();
    let job = Job::new();
    job.finish(Ok(None));
    let op = PtyOp::new("test.pj").step(Step::paste_job(job)).step(Step::send(b"\r".to_vec()));
    run(&mut OpRunner::new(op, env), &host, &state, 100);
    assert!(state.pasted.lock().unwrap().is_empty());
    assert!(state.sent.lock().unwrap().is_empty(), "the Enter is not sent either");
}


#[test]
fn an_empty_handoff_skips_submit_and_can_restore_the_composer() {
    let (state, env, host) = setup();
    let job = Job::new();
    job.finish(Ok(None));
    let held = Job::new();
    held.finish(Ok(Some("unfinished draft".into())));
    let op = PtyOp::new("test.pj")
        .step(Step::paste_job(job).skip_if_empty(2))
        .step(Step::settle(Duration::from_millis(10)))
        .step(Step::send(b"\r".to_vec()))
        .step(Step::restore_composer(held));
    run(&mut OpRunner::new(op, env), &host, &state, 100);
    assert_eq!(*state.pasted.lock().unwrap(), ["unfinished draft"]);
    assert!(state.sent.lock().unwrap().is_empty());
}

#[test]
fn the_badge_names_a_noted_wait_while_it_lasts() {
    let (state, env, host) = setup();
    let job = Job::noted("waiting for P1");
    let op = PtyOp::new("test.wait").badge("→ P2").step(Step::await_job(Arc::clone(&job))).step(Step::settle(Duration::from_secs(1)));
    let mut r = OpRunner::new(op, env);
    run(&mut r, &host, &state, 500);
    let waiting = host.badges.lock().unwrap().drain(..).collect::<Vec<_>>();
    assert!(!waiting.is_empty() && waiting.iter().all(|b| b.starts_with("→ P2 waiting for P1 ")), "{waiting:?}");
    job.finish(Ok(None));
    run(&mut r, &host, &state, 500);
    let after = host.badges.lock().unwrap().clone();
    assert!(!after.is_empty() && after.iter().all(|b| !b.contains("waiting")), "{after:?}");
}

/// A wait on work that can hang goes on once its time on the run's
/// clock is up, also in a pane that has drawn nothing; a line the work
/// was to write is typed as far as the work came, that offer is told
/// it was typed, and the work finishing later no longer counts.
#[test]
fn a_wait_on_work_past_its_time_goes_on_with_what_it_has() {
    let (state, env, host) = setup();
    let job = Job::new();
    let mut send = Step::send(Vec::new());
    send.kind = StepKind::SendJob { job: Arc::clone(&job), unready: b"cmd\r".to_vec() };
    let op = PtyOp::new("test.late").step(Step::await_work(Arc::clone(&job), Duration::from_millis(200))).step(send);
    let typed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let t = Arc::clone(&typed);
    job.offer("cmd --add-dir /w\r".into(), Box::new(move || t.store(true, std::sync::atomic::Ordering::SeqCst)));
    let mut r = OpRunner::new(op, env);
    run(&mut r, &host, &state, 160);
    assert!(state.sent.lock().unwrap().is_empty(), "still waiting");
    run(&mut r, &host, &state, 500);
    let sent = state.sent.lock().unwrap().concat();
    assert_eq!(String::from_utf8_lossy(&sent), "cmd --add-dir /w\r", "typed as far as the work came");
    assert!(typed.load(std::sync::atomic::Ordering::SeqCst), "the offer typed is told so");
    assert!(!job.finish(Ok(Some("cmd --add-dir /w --mcp-config m\r".into()))), "a line was typed without it");
}

fn flag() -> (Arc<AtomicBool>, OnTyped) {
    let typed = Arc::new(AtomicBool::new(false));
    let t = Arc::clone(&typed);
    (typed, Box::new(move || t.store(true, SeqCst)))
}

/// A run that waits on `job` past its time and then types its line at
/// a shell, with the outcome it ends with.
fn line_run(job: &Arc<Job>, env: Box<dyn OpEnv>) -> (OpRunner, Arc<Mutex<Option<OpOutcome>>>) {
    let mut send = Step::send(Vec::new()).at_shell(42);
    send.kind = StepKind::SendJob { job: Arc::clone(job), unready: b"cmd\r".to_vec() };
    let op = PtyOp::new("test.line").step(Step::await_work(Arc::clone(job), Duration::from_millis(200))).step(send);
    let finished: Arc<Mutex<Option<OpOutcome>>> = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&finished);
    (OpRunner::new(op, env).on_finish(move |_, o| *sink.lock().unwrap() = Some(o.clone())), finished)
}

const FULL: &str = "cmd --add-dir /w --mcp-config m\r";

/// A line made from an offer that the shell is not there to read is
/// never typed, and the run ends its job for good: the offer is not
/// told it was typed, and the work finishing later, once the job has
/// settled and before the refusal or after it, no longer counts and is
/// never told so either.  Both orders end the same.
#[test]
fn a_refused_line_ends_its_job_whether_the_work_lands_before_or_after_the_refusal() {
    for between in [true, false] {
        let (state, env, host) = setup();
        let job = Job::new();
        let (offered, on_offer) = flag();
        job.offer("cmd --add-dir /w\r".into(), on_offer);
        let (r, finished) = line_run(&job, env);
        let (late, on_late) = flag();
        let mut r = r;
        if between {
            // the check that refuses the line waits on this lock, so
            // the work lands after the job settled and before the refusal
            let mut not_shell = state.not_shell.lock().unwrap();
            *not_shell = true;
            std::thread::scope(|s| {
                let runner = s.spawn(|| run(&mut r, &host, &state, 500));
                let end = std::time::Instant::now() + Duration::from_secs(10);
                while job.poll().is_none() {
                    assert!(std::time::Instant::now() < end, "the run never settled its job");
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert!(!job.finish_typed(FULL.into(), on_late), "settled: the work lands too late");
                drop(not_shell);
                runner.join().unwrap();
            });
        } else {
            *state.not_shell.lock().unwrap() = true;
            run(&mut r, &host, &state, 500);
            assert!(!job.finish_typed(FULL.into(), on_late), "refused: the work lands too late");
        }
        run(&mut r, &host, &state, 100);
        r.on_end(&host, EndReason::PluginRequested);
        assert!(state.sent.lock().unwrap().is_empty(), "between={between}: nothing typed");
        assert!(matches!(finished.lock().unwrap().as_ref(), Some(OpOutcome::Failed { .. })), "between={between}: {:?}", finished.lock().unwrap());
        assert!(!offered.load(SeqCst) && !late.load(SeqCst), "between={between}: nothing is told it was typed");
        assert_eq!(job.text(), None, "between={between}: the work's line does not count");
    }
}

/// Work that ends before its run types the line: whoever made the line
/// is told it was typed once the run writes it, and never when the
/// shell refuses it.
#[test]
fn work_done_before_its_line_is_typed_is_told_so_only_once_it_is_written() {
    for refused in [false, true] {
        let (state, env, host) = setup();
        *state.not_shell.lock().unwrap() = refused;
        let job = Job::new();
        let (typed, on_typed) = flag();
        assert!(job.finish_typed(FULL.into(), on_typed));
        let (mut r, finished) = line_run(&job, env);
        assert!(!typed.load(SeqCst), "not typed yet");
        run(&mut r, &host, &state, 500);
        r.on_end(&host, EndReason::PluginRequested);
        let sent = String::from_utf8(state.sent.lock().unwrap().concat()).unwrap();
        assert_eq!(sent, if refused { "" } else { FULL });
        assert_eq!(typed.load(SeqCst), !refused, "told exactly when written");
        assert_eq!(matches!(finished.lock().unwrap().as_ref(), Some(OpOutcome::Failed { .. })), refused);
    }
}
