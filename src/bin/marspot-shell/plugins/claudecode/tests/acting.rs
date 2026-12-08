//! Acting only on the claude a decision was made about, and letting a
//! pane go when its wake fails.

use super::*;

#[path = "taking_over.rs"]
mod taking_over;

/// A claude that replaced the one the cycle took down must not get the
/// resume line typed into its prompt: the cycle checks right before it
/// types, as the reclaim does.
#[test]
fn a_cycle_checks_for_a_claude_right_before_typing() {
    let op = profile_cycle_op(Some(&resume_word()), "u-1", true, 4, fid(4242), Some(fid(5151)), 4200, None, &known(), 0)
        .expect("cycle");
    let labels: Vec<&str> = op.steps.iter().map(|s| s.label).collect();
    let stop = labels.iter().position(|l| *l == "stop_background").expect("stop step");
    let guard = labels.iter().rposition(|l| *l == "stop_if_process").expect("guard step");
    let resume = labels.iter().position(|l| *l == "resume").expect("resume step");
    assert!(stop < guard && guard + 1 == resume, "{labels:?}");
    // and before the interrupt that empties the shell's line, which a
    // claude that came back would get instead
    let first = labels.iter().position(|l| *l == "stop_if_process").unwrap();
    let clear = labels.iter().position(|l| *l == "clear_line").expect("the line is emptied");
    assert!(stop < first && first + 2 == clear, "{labels:?}");
    assert!(matches!(op.steps[guard].kind, pty_op::StepKind::StopIfProcess { under: 4200, .. }));
    // the interrupt waits for the shell to hold its terminal, and both
    // it and the line reach nothing but that shell
    assert!(matches!(op.steps[first + 1].kind, pty_op::StepKind::AwaitShell { shell: 4200 }), "{labels:?}");
    assert_eq!(op.steps[clear].at_shell, Some(4200));
    assert_eq!(op.steps[resume].at_shell, Some(4200));
}

/// The automatic move is a timed restart: the first sweep tells the
/// session it moves in a minute and moves nothing, whatever runs; a
/// minute later it moves, with work in flight, a tool running or the
/// process tree unread, and what ran is on the move's line.
#[test]
fn a_quota_move_is_told_a_minute_ahead_and_made_whatever_runs() {
    let home = quota_home("inflight");
    let host = FakeHost::new(home.join("state"));
    let sid = 77u64;
    let mut plugin = stranded_plugin(pane_on_p1(&home, "u-77"), sid);
    let mut busy = scan_of(sid, CcActivity::ToolPending { executing: true });
    busy.new_vetoes.insert(sid, (true, false));
    sweep(&mut plugin, &host, &mut busy);
    assert!(host.submitted.lock().unwrap().is_empty(), "told, not moved yet");
    let told = plugin.stranded.get(&sid).and_then(|s| s.told);
    assert!(told.is_some_and(|(to, _)| to == 2), "{told:?}");
    assert!(host.logged.lock().unwrap().iter().any(|(e, l)| e == "quota.moving.told" && l.contains("P1 → P2 in 60s")));
    // inside the minute nothing happens and nothing is told again
    sweep(&mut plugin, &host, &mut busy);
    assert!(host.submitted.lock().unwrap().is_empty());
    assert_eq!(plugin.stranded.get(&sid).and_then(|s| s.told), told);
    pass_notice(&mut plugin);
    sweep(&mut plugin, &host, &mut busy);
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "a minute later it moves, work and tool or not");
    let moving = host.logged.lock().unwrap().iter().find(|(e, _)| e == "quota.moving").map(|(_, l)| l.clone());
    assert!(moving.as_deref().is_some_and(|l| l.contains("running=tool=1/work=1/turn=1/helpers=0/tasks=")), "{moving:?}");
    assert_eq!(plugin.stranded.get(&sid).and_then(|s| s.told), None);
}

/// A told move whose switch fails to start keeps its notice for one more
/// try, and is then called off; it is never told again in between.
#[test]
fn a_quota_move_whose_switch_fails_is_tried_once_more_then_called_off() {
    let home = quota_home("switch-failed");
    let host = FakeHost::new(home.join("state"));
    let sid = 79u64;
    let mut plugin = stranded_plugin(pane_on_p1(&home, "u-79"), sid);
    let mut scan = scan_of(sid, CcActivity::AwaitingUser);
    sweep(&mut plugin, &host, &mut scan);
    pass_notice(&mut plugin);
    let told = plugin.stranded.get(&sid).and_then(|s| s.told);
    // no client to hand the cycle to: the start fails
    plugin.shelld = None;
    sweep(&mut plugin, &host, &mut scan);
    assert_eq!(plugin.stranded.get(&sid).and_then(|s| s.told), told, "the notice stands for one more try");
    let said = |tag: &str| host.logged.lock().unwrap().iter().filter(|(e, l)| e == tag && l.contains(&format!("sid={sid} "))).count();
    assert_eq!(said("quota.moving.cancelled"), 0);
    sweep(&mut plugin, &host, &mut scan);
    assert!(host.submitted.lock().unwrap().is_empty());
    assert_eq!(plugin.stranded.get(&sid).and_then(|s| s.told), None);
    let off = host.logged.lock().unwrap().iter().any(|(e, l)| e == "quota.moving.cancelled" && l.contains("why=switch_failed told=1"));
    assert!(off, "called off with a word to carry on");
    assert_eq!(said("quota.moving.told"), 1, "not told again in between");
    // and not told again on the passes right after: a start that keeps
    // failing is told every few minutes, not on every pass
    for _ in 0..3 {
        sweep(&mut plugin, &host, &mut scan);
    }
    assert_eq!(said("quota.moving.told"), 1, "no notice right after the call-off");
    for tally in plugin.stranded.values_mut() {
        tally.called_off_at = tally.called_off_at.map(|at| at - 300);
    }
    sweep(&mut plugin, &host, &mut scan);
    assert_eq!(said("quota.moving.told"), 2, "told again once the wait is over");
    assert_eq!(plugin.stranded.get(&sid).map(|s| s.switch_failed), Some(0));
}

/// A refusal move whose notice the inbox never took is called off at
/// its deadline, and no other notice goes out for a while.
#[test]
fn a_quota_move_whose_notice_was_not_delivered_is_called_off() {
    let home = quota_home("undelivered");
    let host = FakeHost::new(home.join("state"));
    let sid = 78u64;
    let mut plugin = stranded_plugin(pane_on_p1(&home, "u-78"), sid);
    let mut scan = scan_of(sid, CcActivity::AwaitingUser);
    sweep(&mut plugin, &host, &mut scan);
    for tally in plugin.stranded.values_mut() {
        tally.told = tally.told.map(|(to, at)| (to, at - marspot_agent::sched::level2::exec::NOTICE_S));
    }
    sweep(&mut plugin, &host, &mut scan);
    assert!(host.submitted.lock().unwrap().is_empty(), "no move without a delivered notice");
    let said = |tag: &str| host.logged.lock().unwrap().iter().filter(|(e, l)| e == tag && l.contains(&format!("sid={sid} "))).count();
    assert_eq!(said("quota.moving.cancelled"), 1);
    sweep(&mut plugin, &host, &mut scan);
    assert_eq!(said("quota.moving.told"), 1, "not told again at once");
}

/// Background agents the account has stopped answering: the session
/// hears what the move ended.
#[test]
fn a_quota_move_tells_the_session_its_agents_were_ended() {
    let home = quota_home("agents-refused");
    let host = FakeHost::new(home.join("state"));
    let sid = 80u64;
    let mut plugin = stranded_plugin(pane_on_p1(&home, "u-80"), sid);
    let refusal = |model: &str| quota::Refusal {
        at: 2_000,
        model: model.into(),
        logged_out: false,
        window: quota::Window::Week,
    };
    let mut failing = scan_of(sid, CcActivity::AwaitingUser);
    failing.new_vetoes.insert(sid, (true, false));
    failing.agent_refused.insert(sid, refusal("opus-5-5"));
    sweep_after_notice(&mut plugin, &host, &mut failing);
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "it moves a minute after its notice");
    let sent = host.sent.lock().unwrap().clone();
    assert!(sent[0].1.contains(".claude-profile-2"), "{:?}", sent[0].1);
    assert!(sent[0].1.contains(&resume_word()), "{:?}", sent[0].1);
    assert!(sent[0].1.contains("子代理"), "told its agents were ended: {:?}", sent[0].1);
}

/// A pane bound to a claude that has since been replaced is not moved:
/// the move re-checks the process it decided about.
#[test]
fn a_quota_move_rechecks_the_claude() {
    let home = quota_home("recheck");
    let host = FakeHost::new(home.join("state"));
    let sid = 78u64;
    let mut meta = pane_on_p1(&home, "u-78");
    meta.claude.start_us += 1;
    let mut plugin = stranded_plugin(meta, sid);
    sweep(&mut plugin, &host, &mut scan_of(sid, CcActivity::AwaitingUser));
    assert!(host.submitted.lock().unwrap().is_empty(), "another process now: not moved");
}

fn parked_plugin(dir: &std::path::Path, sid: u64) -> (FakeHost, ClaudecodePlugin) {
    fs::create_dir_all(dir).unwrap();
    let host = FakeHost::new(dir.to_path_buf());
    let mut plugin = ClaudecodePlugin::new();
    plugin.shelld = Some(Arc::new(ShelldClient::new(None)));
    plugin.armed.insert(sid);
    plugin.dormant.push(DormantRecord {
        shelld_sid: sid,
        uuid: "u-park".into(),
        profile_num: 2,
        config_dir: None,
        project_dir: None,
        choice: CliChoice::default(),
        created_at: std::time::UNIX_EPOCH,
    });
    plugin.held.insert(sid, FrozenLook { badge: "P2 park".into(), title: "proj".into() });
    (host, plugin)
}

fn badges_for(host: &FakeHost, sid: u64) -> Vec<String> {
    host.pane_badges.lock().unwrap().iter().filter(|(s, _)| *s == sid).map(|(_, b)| b.clone()).collect()
}

/// A wake that ends without claude back lets the pane go: not armed,
/// no dormant record, and the frozen badge is cleared rather than
/// re-asserted over a plain shell.
#[test]
fn a_failed_wake_lets_the_pane_go() {
    let tmp = TempDir::new("wake");
    let dir = tmp.path().to_path_buf();
    let sid = 7u64;
    let (host, mut plugin) = parked_plugin(&dir, sid);
    let scan = scan_of(sid, CcActivity::AwaitingUser);
    plugin.publish_looks(&host, &scan);
    assert_eq!(badges_for(&host, sid), vec!["P2 park".to_string()], "parked: the look is held");

    (plugin.wake_reporter(sid))(&pty_op::OpOutcome::TimedOut { step: 7, label: "await_process" });
    plugin.rearm_dormant(&host, &scan);
    assert!(!plugin.armed.contains(&sid));
    assert!(plugin.dormant.is_empty());
    assert!(!plugin.held.contains_key(&sid));
    assert!(!fs::read_to_string(dir.join("dormant.tsv")).unwrap_or_default().contains("u-park"));
    // the scan no longer maps the pane, so letting it go is the one
    // thing that clears its corner
    assert_eq!(
        badges_for(&host, sid),
        vec!["P2 park".to_string(), String::new()],
        "the frozen badge is cleared when the wake fails"
    );

    host.pane_badges.lock().unwrap().clear();
    plugin.publish_looks(&host, &scan);
    assert!(
        badges_for(&host, sid).is_empty(),
        "and the next publish does not put it back over a plain shell: {:?}",
        badges_for(&host, sid)
    );
}

/// A run ended from outside is not a failed wake: the pane may still be
/// parked, so only the arming goes and the re-arm sweep judges it.
#[test]
fn a_cancelled_wake_keeps_the_pane_parked() {
    let tmp = TempDir::new("wake");
    let dir = tmp.path().to_path_buf();
    let sid = 7u64;
    let (host, mut plugin) = parked_plugin(&dir, sid);
    (plugin.wake_reporter(sid))(&pty_op::OpOutcome::Cancelled("plugin"));
    plugin.settle_wake_ends(&host);
    assert!(!plugin.armed.contains(&sid));
    assert_eq!(plugin.dormant.len(), 1);
    assert!(plugin.held.contains_key(&sid));
}

/// A frozen look for a pane that no longer exists is dropped.
#[test]
fn a_held_look_goes_with_its_pane() {
    let tmp = TempDir::new("wake");
    let dir = tmp.path().to_path_buf();
    let (host, mut plugin) = parked_plugin(&dir, 7);
    plugin.held.insert(8, FrozenLook { badge: "P1".into(), title: String::new() });
    plugin.rearm_dormant(&host, &scan_of(7, CcActivity::AwaitingUser));
    assert!(plugin.held.contains_key(&7));
    assert!(!plugin.held.contains_key(&8));
}

/// A CPU sample taken of another process is no baseline: the claude
/// that replaced it started its counter low, which would read as idle.
#[test]
fn a_cpu_baseline_from_another_process_is_no_evidence() {
    let sandbox = sandbox_state_dir();
    let dir = sandbox.path().to_path_buf();
    let child = spawn_fake_claude(&dir);
    let pid = child.id() as i32;
    let host = FakeHost::new(dir.clone());
    host.set_status(7, idle_view(Duration::from_secs(7200)));
    let mut plugin = ClaudecodePlugin::new();
    plugin.shelld = Some(Arc::new(ShelldClient::new(None)));

    let scan = scan_with(7, pid, "aaaa-cccc");
    let now_id = scan.new_meta[&7].claude;
    let before = pidtree::ProcId { pid: now_id.pid, start_us: now_id.start_us - 1 };
    plugin.cpu_samples.insert(7, (before, 1_000, SystemTime::now() - Duration::from_secs(120)));
    plugin.run_idle_policy_at(&host, &scan, TEST_THRESHOLD);
    assert!(plugin.dormant.is_empty(), "the sample was of another process");
    assert!(host.submitted.lock().unwrap().is_empty());
    assert_eq!(plugin.cpu_samples.get(&7).map(|(id, ..)| *id), Some(now_id), "a new baseline");

    // the same process, sampled long enough ago, is evidence
    plugin.cpu_samples.insert(7, (now_id, 1_000, SystemTime::now() - Duration::from_secs(120)));
    plugin.run_idle_policy_at(&host, &scan_with(7, pid, "aaaa-cccc"), TEST_THRESHOLD);
    assert_eq!(plugin.dormant.len(), 1, "and with it the pane is reclaimed");
    drop(child);
}

/// A cycle or a wake whose resume line the shell would refuse fails
/// before claude is taken down: claude keeps running and the pane is not
/// left at its shell.
#[test]
fn a_cycle_and_a_wake_the_shell_would_refuse_leave_claude_running() {
    use crate::plugins::pty_op::shell_back_tests::{assert_checked_before_ending, assert_refused_before_ending};
    let _state = sandbox_state_dir();
    let cycle = || profile_cycle_op(Some(&resume_word()), "u-1", true, 4, fid(4242), Some(fid(5151)), 4200, None, &known(), 0).expect("cycle");
    assert_checked_before_ending(&cycle(), 4200, fid(4242));
    assert_refused_before_ending(cycle(), 4242);
    let wake = reclaim_op("u-1", None, Some(fid(4242)), 4200, None, &known(), 0).expect("wake");
    assert_checked_before_ending(&wake, 4200, fid(4242));
    assert_refused_before_ending(wake, 4242);
}

/// The shell taking the line, the cycle goes on as before: claude is
/// taken down and the resume line typed at the shell.
#[test]
fn a_cycle_the_shell_accepts_ends_claude_and_types_the_resume() {
    let _state = sandbox_state_dir();
    let op = profile_cycle_op(Some(&resume_word()), "u-1", true, 4, fid(4242), None, 4200, None, &known(), 0).expect("cycle");
    let ran = crate::plugins::pty_op::shell_back_tests::run_with(op, 4242, false, 30_000);
    assert_eq!(ran.signals.first(), Some(&(4242, libc::SIGTERM)), "{:?}", ran.signals);
    assert!(!ran.alive.contains(&4242));
    assert_eq!(ran.sent.first().map(String::as_str), Some("\x03"), "{:?}", ran.logs);
    assert!(ran.sent.iter().any(|l| l.contains("--resume u-1")), "{:?} {:?}", ran.sent, ran.logs);
}
