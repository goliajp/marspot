//! The badge menu's account switch submits a switch only once peerbus
//! has said the session may move, and resumes the thread by id.

use marspot_term::id_hash::IdMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use super::pane::{PaneCodex, RELEASED, RELEASE_CLOCK};
use super::CodexPlugin;
use crate::plugins::handoff::{self, Agent};
use crate::plugins::peerbus::moving::{self, Ask, Held, Listener, Released, Verdict};
use crate::plugins::peerbus::{publish_threads, ThreadView};
use crate::plugins::{pty_op, LogLevel, PaneStatusView, Plugin, PluginError, PluginHost};
use marspot_agent::state::{BusyKind, PaneStatus};
use marspot_proc::ProcId;
use marspot::ui::strings::Msg;
use marspot_term::test_env::{EnvGuard, TempDir};

const THREAD: &str = "01a133f4-8e7b-7331-9630-9c40ff4b467f";

#[derive(Default)]
struct Recorder {
    submitted: Mutex<Vec<(u64, pty_op::PtyOp)>>,
    /// How long the pane's terminal has been quiet, if it is.
    quiet: Mutex<Option<Duration>>,
}

impl PluginHost for Recorder {
    fn state_dir(&self) -> Result<PathBuf, PluginError> {
        Ok(std::env::temp_dir())
    }
    fn log(&self, _l: LogLevel, _t: &str, _m: &str) {}
    fn submit_pty_op_at(&self, sid: u64, op: pty_op::PtyOp, _start_at: usize) -> Result<(), PluginError> {
        self.submitted.lock().unwrap().push((sid, op));
        Ok(())
    }
    fn pane_status(&self, _sid: u64) -> Result<Option<PaneStatusView>, PluginError> {
        let quiet = *self.quiet.lock().unwrap();
        Ok(Some(match quiet {
            Some(held) => PaneStatusView { status: PaneStatus::Busy(BusyKind::ForegroundJob), held, quiescent: true },
            None => PaneStatusView { status: PaneStatus::Busy(BusyKind::Working), held: Duration::ZERO, quiescent: false },
        }))
    }
}

impl Recorder {
    fn names(&self) -> Vec<&'static str> {
        self.submitted.lock().unwrap().iter().map(|(_, op)| op.name).collect()
    }
}

struct World {
    _home: TempDir,
    _env: EnvGuard,
    plugin: CodexPlugin,
    host: Recorder,
    asks: Listener,
    /// Last, so it is let go after everything else.
    _turn: std::sync::MutexGuard<'static, ()>,
}

const SID: u64 = 31;
const CODEX: ProcId = ProcId { pid: i32::MAX, start_us: 1 };

/// A codex pane on profile 1, peerbus bound to its thread when `bound`,
/// and a worker that takes asks without answering them.
fn world(argv: &[&str], bound: bool) -> World {
    let turn = moving::test_turn();
    let home = TempDir::new("codex-switch");
    for d in [".codex-profile-1", ".codex-profile-2"] {
        std::fs::create_dir_all(home.path().join(d)).unwrap();
    }
    let mut env = EnvGuard::new();
    env.set("HOME", home.path()).set("MARSPOT_STATE_DIR", home.join("state"));
    let mut plugin = CodexPlugin::new();
    let argv = Some(argv.iter().map(|a| a.to_string()).collect());
    plugin.panes.insert(SID, PaneCodex { sid: SID, codex: CODEX, shell_pid: i32::MAX, profile: Some(1), argv });
    let mut views = IdMap::default();
    if bound {
        let home1 = home.path().join(".codex-profile-1");
        views.insert(SID, ThreadView { codex: CODEX, home: home1, thread: THREAD.into(), idle: true, turn_running: false, ends: Default::default(), resume_unconfirmed_until: None });
    }
    publish_threads(views);
    let asks = Listener::connect();
    World { _home: home, _env: env, plugin, host: Recorder::default(), asks, _turn: turn }
}

fn go(home: PathBuf) -> Verdict {
    Verdict::Go { thread: THREAD.into(), home, released: Released(pty_op::Job::new()) }
}

impl World {
    fn pick_p2(&mut self) {
        self.plugin.on_pane_badge_menu_action(&self.host, SID, handoff::profile_tag(Agent::Codex, 2));
    }

    fn old_home(&self) -> PathBuf {
        self._home.path().join(".codex-profile-1")
    }

    fn begin_ask(&self) -> Ask {
        Ask::Begin {
            sid: SID,
            codex: CODEX,
            kind: moving::MoveKind::Manual { target: self._home.path().join(".codex-profile-2") },
        }
    }

    /// Pick P2, be told to go, and return the switch op's end hook.
    fn switched(&mut self) -> pty_op::OnEnd {
        self.pick_p2();
        assert_eq!(self.asks.next(), Some(self.begin_ask()));
        moving::post(SID, CODEX, go(self.old_home()));
        self.plugin.follow_switches(&self.host);
        assert_eq!(self.asks.next(), Some(Ask::Submitted { sid: SID, codex: CODEX }), "the mark lasts while the op waits its turn");
        let ops = self.host.submitted.lock().unwrap();
        assert_eq!(ops.iter().map(|(_, o)| o.name).collect::<Vec<_>>(), ["codex.profile_switch"]);
        ops[0].1.on_end.clone().expect("the switch hears how it ended")
    }
}

/// The composer job of the op's capture step, or of its restore step.
fn job_of(op: &pty_op::PtyOp, capture: bool) -> Option<std::sync::Arc<pty_op::Job>> {
    op.steps.iter().find_map(|s| match &s.kind {
        pty_op::StepKind::CaptureComposer { job, .. } if capture => Some(std::sync::Arc::clone(job)),
        pty_op::StepKind::RestoreComposer(job) if !capture => Some(std::sync::Arc::clone(job)),
        _ => None,
    })
}

fn line_of(op: &pty_op::PtyOp) -> String {
    op.steps
        .iter()
        .filter_map(|s| match &s.kind {
            pty_op::StepKind::Send(b) => Some(String::from_utf8_lossy(b).into_owned()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_session_peerbus_holds_is_not_switched_and_says_why() {
    for (held, hint) in [
        (Held::Busy, Msg::BadgeCodexTurnRunning),
        (Held::ChildRunning, Msg::BadgeCodexAgentRunning),
        (Held::Queued, Msg::BadgeCodexQueued),
        (Held::Moving, Msg::BadgeCodexSwitching),
        (Held::NotBound, Msg::BadgeCodexNotTracked),
        (Held::Unknown, Msg::BadgeCodexStateUnknown),
    ] {
        let mut w = world(&["codex"], true);
        w.pick_p2();
        assert_eq!(w.asks.next(), Some(w.begin_ask()), "peerbus was asked");
        moving::post(SID, CODEX, Verdict::Held(held));
        w.plugin.follow_switches(&w.host);
        assert_eq!(w.host.names(), Vec::<&str>::new(), "{held:?}: no op");
        assert_eq!(w.plugin.hint_for(SID), Some(hint), "{held:?}");
        assert!(w.plugin.hinted(SID, "P1@codex".into()).starts_with("P1@codex ⚠"), "{held:?}");
        assert_eq!(w.asks.next(), None, "{held:?}: nothing marked, nothing to end");
    }
}

#[test]
fn a_pick_while_a_switch_is_on_its_way_is_held() {
    let mut w = world(&["codex", "resume", THREAD], true);
    w.pick_p2();
    w.pick_p2();
    assert!(w.asks.next().is_some());
    assert_eq!(w.asks.next(), None, "asked once");
    assert_eq!(w.plugin.hint_for(SID), Some(Msg::BadgeCodexSwitching));
    assert_eq!(w.host.names(), Vec::<&str>::new());
}

#[test]
fn a_custom_command_line_is_not_switched() {
    // what the old menu left behind: `resume --last '<prompt>'`
    for bound in [true, false] {
        let mut w = world(&["codex", "resume", "--last", "go on"], bound);
        *w.host.quiet.lock().unwrap() = Some(Duration::from_secs(60));
        w.pick_p2();
        assert_eq!(w.asks.next(), None, "peerbus not even asked");
        assert_eq!(w.plugin.hint_for(SID), Some(Msg::BadgeCodexCustomCommand), "bound: {bound}");
        assert_eq!(w.host.names(), Vec::<&str>::new(), "not handed off either");
    }
}

/// Peerbus had not bound a pane, and the pick typed a fresh codex under
/// the other account with a summary pasted in, leaving the real
/// conversation behind.
#[test]
fn a_thread_peerbus_does_not_know_is_refused_never_handed_off() {
    for (quiet, argv) in [
        (None, &["codex"][..]),
        (Some(Duration::from_secs(60)), &["codex"][..]),
        (Some(Duration::from_secs(60)), &["codex", "-m", "gpt-6.2-astra"][..]),
        // an id on the command line that peerbus could not bind
        (Some(Duration::from_secs(60)), &["codex", "resume", THREAD][..]),
    ] {
        let mut w = world(argv, false);
        *w.host.quiet.lock().unwrap() = quiet;
        w.pick_p2();
        assert_eq!(w.asks.next(), None, "{argv:?}: nothing for peerbus to decide");
        assert_eq!(w.host.names(), Vec::<&str>::new(), "{argv:?}: no switch, no hand-off");
        assert_eq!(w.plugin.hint_for(SID), Some(Msg::BadgeCodexThreadUnknown), "{argv:?}");
        assert!(w.plugin.hinted(SID, "P1@codex".into()).starts_with("P1@codex ⚠"), "said beside the badge");
    }
}

/// The thread's rollout under the old home, last turn on `model`.
fn rollout(w: &World, model: &str) {
    let day = w.old_home().join("sessions/2026/11/27");
    std::fs::create_dir_all(&day).unwrap();
    let turn = format!("{{\"type\":\"turn_context\",\"payload\":{{\"cwd\":\"/w\",\"model\":\"{model}\",\"effort\":\"high\"}}}}\n");
    std::fs::write(day.join(format!("rollout-2026-11-27T01-00-00-{THREAD}.jsonl")), turn).unwrap();
}

#[test]
fn a_session_that_may_move_is_resumed_by_id_under_the_new_home() {
    let mut w = world(&["codex"], true);
    rollout(&w, "gpt-5.5-codex");
    w.switched();
    let ops = w.host.submitted.lock().unwrap();
    let line = line_of(&ops[0].1);
    assert!(line.contains(&format!("codex resume {THREAD}")) && !line.contains("--last"), "{line}");
    assert!(line.contains("-m gpt-5.5-codex"), "the thread's model, not the shared config's: {line}");
    assert!(line.contains(".codex-profile-2'"), "{line}");
    assert!(!line.contains("model_reasoning_effort"), "{line}");
    assert!(ops[0].1.steps.iter().any(|s| s.label == RELEASED), "waits for the old home");
    // the wait is counted from the TUI's end, which the op reports
    let clock = ops[0].1.steps.iter().find(|s| s.label == RELEASE_CLOCK).expect("a clock step");
    let pty_op::StepKind::Call(f) = &clock.kind else { panic!("a call") };
    assert_eq!(f(), Ok(()));
    assert_eq!(w.asks.next(), Some(Ask::Terminated { sid: SID, codex: CODEX }));
    drop(ops);
    // a second go for the switch under way does nothing
    moving::post(SID, CODEX, go(PathBuf::from("/x")));
    w.plugin.follow_switches(&w.host);
    assert_eq!(w.host.names().len(), 1);
    assert_eq!(w.asks.next(), None);
}

#[test]
fn a_go_for_a_switch_no_longer_asked_for_unmarks_the_pane() {
    // a go nobody asked for
    let mut w = world(&["codex"], true);
    moving::post(SID + 1, CODEX, go(PathBuf::from("/x")));
    w.plugin.follow_switches(&w.host);
    assert_eq!(w.asks.next(), Some(Ask::End { sid: SID + 1, codex: CODEX }));

    // the pane's codex went while the verdict was on its way
    drop(w);
    let mut w = world(&["codex"], true);
    w.pick_p2();
    assert!(matches!(w.asks.next(), Some(Ask::Begin { .. })));
    w.plugin.panes.remove(&SID);
    w.plugin.follow_switches(&w.host);
    assert_eq!(w.asks.next(), Some(Ask::End { sid: SID, codex: CODEX }), "dropped while waiting");
    moving::post(SID, CODEX, go(w.old_home()));
    w.plugin.follow_switches(&w.host);
    assert_eq!(w.asks.next(), Some(Ask::End { sid: SID, codex: CODEX }), "and the late go");
    assert_eq!(w.host.names(), Vec::<&str>::new());

    // gone in the same tick the go came
    drop(w);
    let mut w = world(&["codex"], true);
    w.pick_p2();
    assert!(matches!(w.asks.next(), Some(Ask::Begin { .. })));
    w.plugin.panes.remove(&SID);
    moving::post(SID, CODEX, go(w.old_home()));
    w.plugin.follow_switches(&w.host);
    assert_eq!(w.asks.next(), Some(Ask::End { sid: SID, codex: CODEX }));
    assert_eq!(w.host.names(), Vec::<&str>::new());
}

#[test]
fn a_switch_op_that_did_not_finish_unmarks_the_pane() {
    let mut w = world(&["codex"], true);
    let on_end = w.switched();
    on_end(&pty_op::OpOutcome::Cancelled("escape"));
    assert_eq!(w.asks.next(), Some(Ask::End { sid: SID, codex: CODEX }));
    w.plugin.follow_switches(&w.host);
    assert_eq!(w.host.names(), ["codex.profile_switch"], "nothing more");

    drop(w);
    let mut w = world(&["codex"], true);
    let on_end = w.switched();
    on_end(&pty_op::OpOutcome::Done);
    assert_eq!(w.asks.next(), Some(Ask::Ready { sid: SID, codex: CODEX, effort: None }), "only after the composer is restored");
}

#[test]
fn failing_to_open_the_target_reports_that_the_switch_did_not_complete() {
    let mut w = world(&["codex"], true);
    let on_end = w.switched();
    on_end(&pty_op::OpOutcome::TimedOut { step: 9, label: "first_frame" });
    w.plugin.follow_switches(&w.host);
    assert_eq!(w.plugin.hint_for(SID), Some(Msg::BadgeCodexSwitchFailed));
}

#[test]
fn an_old_home_that_keeps_the_session_gets_the_tui_back() {
    let mut w = world(&["codex"], true);
    rollout(&w, "gpt-5.5-codex");
    let on_end = w.switched();
    on_end(&pty_op::OpOutcome::Failed { step: 3, label: RELEASED, err: "still loaded".into() });
    assert_eq!(w.asks.next(), Some(Ask::End { sid: SID, codex: CODEX }));
    w.plugin.follow_switches(&w.host);
    assert_eq!(w.host.names(), ["codex.profile_switch", "codex.switch_back"]);
    let ops = w.host.submitted.lock().unwrap();
    let line = line_of(&ops[1].1);
    assert!(line.contains(&format!("codex resume {THREAD}")) && line.contains(".codex-profile-1'"), "{line}");
    assert!(line.contains("-m gpt-5.5-codex"), "{line}");
    assert!(!ops[1].1.steps.iter().any(|s| s.label == RELEASED), "the same home has nothing to let go of");
    // what was unsent in the TUI the switch ended comes back in this one
    assert!(job_of(&ops[1].1, true).is_none(), "a shell prompt has no composer to take");
    let (took, gives) = (job_of(&ops[0].1, true).unwrap(), job_of(&ops[1].1, false).unwrap());
    assert!(std::sync::Arc::ptr_eq(&took, &gives));
    drop(ops);
    assert_eq!(w.plugin.hint_for(SID), Some(Msg::BadgeCodexStillLoaded));
}

#[test]
fn a_line_marspot_typed_with_a_model_can_be_switched() {
    let v = |s: &str| s.split(' ').map(str::to_string).collect::<Vec<_>>();
    assert!(super::switch::movable_argv(&v(&format!("codex resume {THREAD} -m gpt-5.5"))));
    assert!(super::switch::movable_argv(&v("codex -m gpt-5.5")));
    assert!(super::switch::movable_argv(&v(&format!("codex resume {THREAD} -m gpt-5.5 -c model_reasoning_effort=high"))));
    assert!(super::switch::movable_argv(&v("codex")));
    assert!(!super::switch::movable_argv(&v("codex resume --last -m gpt-5.5")), "no thread id");
}
