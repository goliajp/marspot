//! What a run does with the jobs it waits on.

use super::tests::{fid, run, setup};
use super::*;
use std::sync::Mutex;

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

/// A line made from an offer that the shell is not there to read is
/// never typed: the offer is not told it was, the run fails, and the
/// work's outcome still counts.
#[test]
fn an_offer_refused_by_the_shell_check_is_not_taken_as_typed() {
    let (state, env, host) = setup();
    *state.not_shell.lock().unwrap() = true;
    let job = Job::new();
    let mut send = Step::send(Vec::new()).at_shell(42);
    send.kind = StepKind::SendJob { job: Arc::clone(&job), unready: b"cmd\r".to_vec() };
    let op = PtyOp::new("test.refused").step(Step::await_work(Arc::clone(&job), Duration::from_millis(200))).step(send);
    let typed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let t = Arc::clone(&typed);
    job.offer("cmd --add-dir /w\r".into(), Box::new(move || t.store(true, std::sync::atomic::Ordering::SeqCst)));
    let finished: Arc<Mutex<Option<OpOutcome>>> = Arc::new(Mutex::new(None));
    let sink = Arc::clone(&finished);
    let mut r = OpRunner::new(op, env).on_finish(move |_, o| *sink.lock().unwrap() = Some(o.clone()));
    run(&mut r, &host, &state, 500);
    assert!(state.sent.lock().unwrap().is_empty(), "nothing typed");
    r.on_end(&host, EndReason::PluginRequested);
    assert!(matches!(finished.lock().unwrap().as_ref(), Some(OpOutcome::Failed { .. })), "the run fails: {:?}", finished.lock().unwrap());
    assert!(!typed.load(std::sync::atomic::Ordering::SeqCst), "the offer is not told it was typed");
    assert!(job.finish(Ok(Some("cmd --add-dir /w --mcp-config m\r".into()))), "the work's outcome still counts");
}
