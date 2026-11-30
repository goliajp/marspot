use super::*;

fn t0() -> Instant {
    Instant::now()
}

fn fg() -> Generic {
    Generic::Foreground { pgid: 600, leader: None }
}

fn obs(generic: Generic, activity: Activity) -> Observation {
    Observation { generic, activity, pty_quiet: true }
}

/// Drive `n` identical observations, returning the changes.
fn feed(m: &mut PaneMachine, o: Observation, n: u32, base: Instant) -> Vec<Change> {
    (0..n)
        .filter_map(|i| m.observe(o.clone(), base + Duration::from_secs(i as u64 + 1)))
        .collect()
}

// ── the composition table ─────────────────────────────────────

#[test]
fn compose_is_total_over_the_alphabets() {
    let generics = [
        Generic::Idle,
        Generic::PromptWithJobs { stopped: 1, running: 0 },
        Generic::PromptWithJobs { stopped: 0, running: 2 },
        fg(),
        Generic::Unknown,
    ];
    let activities = [
        Activity::Absent,
        Activity::AwaitingUser,
        Activity::Working,
        Activity::ToolPending { executing: true },
        Activity::ToolPending { executing: false },
        Activity::Dormant,
        Activity::Unknown,
    ];
    // Every pair maps somewhere, and only the two intended pairs
    // are quiet.  This is the property the whole design rests on,
    // so it is asserted over the full cross product rather than
    // spot-checked.
    let mut quiet = Vec::new();
    for g in &generics {
        for a in activities {
            let s = compose(g, a, true);
            if s.is_quiet() {
                quiet.push((g.label(), a.label(), s));
            }
        }
    }
    assert_eq!(
        quiet,
        vec![
            ("idle", "absent", PaneStatus::Empty),
            ("idle", "dormant", PaneStatus::Dormant),
            ("foreground", "awaiting_user", PaneStatus::AwaitingUser),
        ],
        "exactly three pairs may be quiet, and each means something \
         different: nothing here, something parked here, something \
         waiting for you"
    );
    // Only one of the quiet states carries a debt.
    assert!(PaneStatus::Dormant.owes_restore());
    assert!(!PaneStatus::Empty.owes_restore());
    assert!(!PaneStatus::AwaitingUser.owes_restore());
}

/// The regression the machine was built for: a suspended job is
/// busy, not idle.  The old model reported this pane as "at a
/// prompt", indistinguishable from an empty one.
#[test]
fn a_suspended_job_is_busy_not_empty() {
    let s = compose(
        &Generic::PromptWithJobs { stopped: 1, running: 0 },
        Activity::AwaitingUser,
        true,
    );
    assert_eq!(s, PaneStatus::Busy(BusyKind::StoppedJobs));
    assert!(!s.is_quiet(), "a ^Z'd program must never read as quiet");
}

#[test]
fn a_background_job_is_busy_too() {
    let s = compose(
        &Generic::PromptWithJobs { stopped: 0, running: 1 },
        Activity::Absent,
        true,
    );
    assert_eq!(s, PaneStatus::Busy(BusyKind::BackgroundJobs));
}

/// A binding that outlives its process: the kernel says the pane
/// is empty while the transcript says a turn is in flight.
#[test]
fn a_stale_binding_is_a_contradiction_not_a_quiet_pane() {
    for a in [
        Activity::Working,
        Activity::AwaitingUser,
        Activity::ToolPending { executing: false },
    ] {
        let s = compose(&Generic::Idle, a, true);
        assert!(
            matches!(s, PaneStatus::Contradiction { .. }),
            "idle + {a:?} must be a contradiction, got {s:?}"
        );
        assert!(!s.is_quiet());
    }
}

#[test]
fn unknown_on_either_side_poisons_unless_jobs_are_known() {
    assert_eq!(
        compose(&Generic::Unknown, Activity::AwaitingUser, true),
        PaneStatus::Unknown
    );
    assert_eq!(compose(&fg(), Activity::Unknown, true), PaneStatus::Unknown);
    // …but a suspended job is a fact even with no reporter.
    assert_eq!(
        compose(
            &Generic::PromptWithJobs { stopped: 2, running: 0 },
            Activity::Unknown,
            true,
        ),
        PaneStatus::Busy(BusyKind::StoppedJobs)
    );
}

/// A dormant pane is quiet but is NOT an empty one.  A second
/// layer reclaiming shells must be able to tell them apart, which
/// is exactly what the plugin-private flag it replaces could not
/// offer.
#[test]
fn a_dormant_pane_is_quiet_but_distinguishable_from_empty() {
    let dormant = compose(&Generic::Idle, Activity::Dormant, true);
    assert_eq!(dormant, PaneStatus::Dormant);
    assert!(dormant.is_quiet());
    assert!(dormant.owes_restore());
    assert_ne!(dormant, compose(&Generic::Idle, Activity::Absent, true));
}

/// The program came back (woken, or restarted by hand) before the
/// plugin's next report: the kernel wins, the pane reads busy.
#[test]
fn a_stale_dormant_report_loses_to_a_running_job() {
    assert_eq!(
        compose(&fg(), Activity::Dormant, true),
        PaneStatus::Busy(BusyKind::ForegroundJob)
    );
}

/// A pane that is writing to its terminal is busy, whatever the
/// transcript and the process table say.
///
/// This is the case the other two miss, and it showed up on
/// screen: a session mid-thought had finished its last turn (so
/// the transcript said "awaiting user"), had nothing but helpers
/// under it, and burned no measurable CPU — while its spinner
/// wrote to the terminal several times a second.  It was dimmed as
/// resting while visibly working.
#[test]
fn a_pane_writing_to_its_terminal_is_busy_whatever_else_says() {
    assert_eq!(
        compose(&fg(), Activity::AwaitingUser, false),
        PaneStatus::Busy(BusyKind::Output)
    );
    assert_eq!(
        compose(&Generic::Idle, Activity::Absent, false),
        PaneStatus::Busy(BusyKind::Output),
        "a shell printing output is busy too"
    );
    assert!(!compose(&fg(), Activity::AwaitingUser, false).is_quiet());
    // A parked pane is the exception: its picture is frozen, and
    // the only thing that could write is the resume line we type
    // ourselves.
    assert_eq!(
        compose(&Generic::Idle, Activity::Dormant, false),
        PaneStatus::Dormant
    );
}

#[test]
fn an_unbound_pane_running_something_is_a_plain_job() {
    assert_eq!(
        compose(&fg(), Activity::Absent, true),
        PaneStatus::Busy(BusyKind::ForegroundJob)
    );
}

// ── the machine ───────────────────────────────────────────────

#[test]
fn entering_a_quiet_state_needs_confirmation() {
    let base = t0();
    let mut m = PaneMachine::new(base);
    let quiet = obs(fg(), Activity::AwaitingUser);
    for i in 1..CONFIRM_TICKS {
        assert!(
            m.observe(quiet.clone(), base + Duration::from_secs(i as u64)).is_none(),
            "commit at observation {i} — too early"
        );
        assert!(!m.quiescent());
    }
    let change = m
        .observe(quiet, base + Duration::from_secs(CONFIRM_TICKS as u64))
        .expect("commit on the CONFIRM_TICKS-th agreeing observation");
    assert_eq!(change.to, PaneStatus::AwaitingUser);
    assert!(m.quiescent());
}

#[test]
fn leaving_a_quiet_state_is_immediate() {
    let base = t0();
    let mut m = PaneMachine::new(base);
    feed(&mut m, obs(fg(), Activity::AwaitingUser), CONFIRM_TICKS, base);
    assert!(m.quiescent());
    let change = m
        .observe(obs(fg(), Activity::Working), base + Duration::from_secs(10))
        .expect("busy commits at once");
    assert_eq!(change.to, PaneStatus::Busy(BusyKind::Working));
    assert!(!m.quiescent());
}

/// A pane that flickers through "awaiting user" between two tool
/// calls must never become actionable.
#[test]
fn flapping_never_reaches_a_quiet_state() {
    let base = t0();
    let mut m = PaneMachine::new(base);
    let quiet = obs(fg(), Activity::AwaitingUser);
    let busy = obs(fg(), Activity::ToolPending { executing: true });
    for i in 0..20 {
        let o = if i % 2 == 0 { quiet.clone() } else { busy.clone() };
        m.observe(o, base + Duration::from_secs(i + 1));
        assert!(
            !m.quiescent(),
            "alternating observations must not confirm a quiet state"
        );
    }
}

/// Confirmation counts CONSECUTIVE agreement: an interruption
/// restarts it, it does not accumulate.
#[test]
fn confirmation_restarts_after_an_interruption() {
    let base = t0();
    let mut m = PaneMachine::new(base);
    let quiet = obs(fg(), Activity::AwaitingUser);
    m.observe(quiet.clone(), base + Duration::from_secs(1));
    m.observe(quiet.clone(), base + Duration::from_secs(2));
    // One dissenting sample resets the count…
    m.observe(obs(fg(), Activity::Working), base + Duration::from_secs(3));
    m.observe(quiet.clone(), base + Duration::from_secs(4));
    m.observe(quiet.clone(), base + Duration::from_secs(5));
    assert!(!m.quiescent(), "two fresh agreements are not three");
    m.observe(quiet, base + Duration::from_secs(6));
    assert!(m.quiescent());
}

#[test]
fn steady_state_emits_no_changes_and_keeps_its_clock() {
    let base = t0();
    let mut m = PaneMachine::new(base);
    feed(&mut m, obs(fg(), Activity::Working), 1, base);
    let changes = feed(&mut m, obs(fg(), Activity::Working), 5, base);
    assert!(changes.is_empty(), "unchanged observations are silent");
    assert!(
        m.age(base + Duration::from_secs(30)) >= Duration::from_secs(29),
        "the clock measures the state, not the sweep"
    );
}

#[test]
fn a_change_reports_how_long_the_previous_state_held() {
    let base = t0();
    let mut m = PaneMachine::new(base);
    m.observe(obs(fg(), Activity::Working), base + Duration::from_secs(1));
    let c = m
        .observe(
            obs(fg(), Activity::ToolPending { executing: true }),
            base + Duration::from_secs(61),
        )
        .expect("state moved");
    assert_eq!(c.from, PaneStatus::Busy(BusyKind::Working));
    assert_eq!(c.held, Duration::from_secs(60));
}

/// Contradictions commit immediately (they are not quiet) so the
/// log records the disagreement the moment it appears.
#[test]
fn a_contradiction_commits_at_once_and_is_never_quiescent() {
    let base = t0();
    let mut m = PaneMachine::new(base);
    let c = m
        .observe(
            obs(Generic::Idle, Activity::Working),
            base + Duration::from_secs(1),
        )
        .expect("contradiction commits at once");
    assert!(matches!(c.to, PaneStatus::Contradiction { .. }));
    assert!(!m.quiescent());
}

#[test]
fn labels_are_stable_for_grepping() {
    assert_eq!(PaneStatus::Empty.label(), "empty");
    assert_eq!(PaneStatus::AwaitingUser.label(), "awaiting_user");
    assert_eq!(
        PaneStatus::Busy(BusyKind::StoppedJobs).label(),
        "busy:stopped_jobs"
    );
    assert_eq!(
        PaneStatus::Contradiction { generic: "idle", activity: "working" }.label(),
        "contradiction:idle/working"
    );
    assert_eq!(PaneStatus::Unknown.label(), "unknown");
}
