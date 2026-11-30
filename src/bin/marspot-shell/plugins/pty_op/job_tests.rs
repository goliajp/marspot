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
