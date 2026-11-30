//! A wait on a noted job says so beside the badge, and only while it
//! waits.

use super::tests::{run, setup};
use super::*;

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

/// A job made to give up at a deadline lets its wait go on once the
/// deadline passes, and a line it was to write is typed as far as the
/// work came, else as the run was given it.
#[test]
fn a_job_past_its_deadline_goes_on_with_what_it_has() {
    let (state, env, host) = setup();
    let job = Job::until(std::time::Instant::now() + Duration::from_millis(200));
    assert!(job.poll().is_none(), "not yet");
    let mut send = Step::send(Vec::new());
    send.kind = StepKind::SendJob { job: Arc::clone(&job), unready: b"cmd\r".to_vec() };
    let op = PtyOp::new("test.late").step(Step::await_job(Arc::clone(&job))).step(send);
    job.offer("cmd --add-dir /w\r".into());
    // the deadline is on the wall clock, not the runner's
    std::thread::sleep(Duration::from_millis(250));
    let mut r = OpRunner::new(op, env);
    run(&mut r, &host, &state, 1500);
    assert_eq!(job.poll(), Some(Ok(())), "past the deadline");
    let sent = state.sent.lock().unwrap().concat();
    assert_eq!(String::from_utf8_lossy(&sent), "cmd --add-dir /w\r", "typed as far as the work came");
}
