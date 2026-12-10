//! A switch that ends with claude gone starts the same conversation
//! again: pane 430 on 2026-12-10, whose switch to P11 timed out at the
//! wait for the shell's prompt and left the pane at a bare shell.

use super::*;
use crate::plugins::claudecode::cycle_relaunch::{After, after_switch, relaunch_word};
use crate::plugins::pty_op::OpOutcome;

const UUID: &str = "384eb23e-e363-4802-988a-5db7a8fea3d9";

/// The steps of that switch, as the log numbered them (1/17 to 17/17).
const LOGGED: [&str; 17] = [
    "capture_composer", "hold_settle", "shell_back", "terminate", "stop_if_process", "await_shell", "clear_line",
    "fresh_prompt", "stop_if_process", "carry_trust", "resume", "after_typed", "await_process", "watch_process",
    "await_tui_ready", "first_frame", "restore_composer",
];

fn at(labels: &[&str], label: &str) -> usize {
    labels.iter().position(|l| *l == label).expect(label)
}

/// The logged outcome restarts claude on the account the switch was
/// for: its line was never typed, so nothing says that account cannot
/// take it.  Past the line, claude goes back where it came from.
#[test]
fn a_switch_that_stopped_after_claude_was_taken_down_is_relaunched() {
    let (t, r) = (at(&LOGGED, "terminate"), at(&LOGGED, "resume"));
    let logged = OpOutcome::TimedOut { step: 7, label: "fresh_prompt" };
    assert_eq!(LOGGED[7], "fresh_prompt");
    assert!(matches!(after_switch(&logged, t, r, 12, 11), After::Relaunch { profile: 11, .. }));
    let refused = OpOutcome::Failed { step: at(&LOGGED, "await_process"), label: "await_process", err: "gone".into() };
    assert!(matches!(after_switch(&refused, t, r, 12, 11), After::Relaunch { profile: 12, .. }));
    let not_typed = OpOutcome::Failed { step: r, label: "resume", err: "not the shell".into() };
    assert!(matches!(after_switch(&not_typed, t, r, 12, 11), After::Relaunch { profile: 11, .. }));
    let before = OpOutcome::Failed { step: at(&LOGGED, "shell_back"), label: "shell_back", err: "held".into() };
    assert_eq!(after_switch(&before, t, r, 12, 11), After::Nothing, "claude was never taken down");
    assert_eq!(after_switch(&OpOutcome::Done, t, r, 12, 11), After::Nothing);
    let late = OpOutcome::DrawnLate { step: 15, label: "first_frame", skipped: vec![] };
    assert_eq!(after_switch(&late, t, r, 12, 11), After::Nothing, "a late first frame is claude up");
    // on the target it hears the switch's own word; back on the source,
    // that the switch did not happen
    assert_eq!(relaunch_word(11, 11, Some("done")).as_deref(), Some("done"));
    let back = relaunch_word(12, 11, Some("done")).unwrap();
    assert!(back.contains("P11") && back.contains("没有成功"), "{back}");
}

struct Switched {
    _home: TestHome,
    host: FakeHost,
    plugin: ClaudecodePlugin,
    labels: Vec<&'static str>,
}

/// Pane 7 switched from P12 to P11 on that conversation, its run not
/// ended yet.
fn switched(tag: &str) -> Switched {
    let home = TestHome::new(&format!("cc-relaunch-{tag}"));
    for n in [11u8, 12] {
        fs::create_dir_all(home.join(format!(".claude-profile-{n}/sessions"))).unwrap();
    }
    let host = FakeHost::new(home.join("state"));
    let mut plugin = ClaudecodePlugin::new();
    plugin.shelld = Some(Arc::new(ShelldClient::new(None)));
    let meta = BindMeta {
        bound_by: "test",
        profile_num: 12,
        config_dir: Some(home.join(".claude-profile-12").to_string_lossy().into_owned()),
        uuid: UUID.to_string(),
        claude: live_claude(),
        project_basename: String::new(),
        project_dir: None,
        refused_at: None,
        transcript_at: SystemTime::now(),
        has_transcript: true,
    };
    let say = Some("switched".to_string());
    assert!(plugin.start_profile_cycle_to(&host, 7, meta, 11, say, known(), marspot_agent::switch::rules::Leave::Asked));
    let labels = host.submitted.lock().unwrap()[0].1.clone();
    Switched { _home: home, host, plugin, labels }
}

impl Switched {
    fn ends(&mut self, outcome: OpOutcome) {
        self.plugin.relaunch.ends.lock().unwrap().push((7, outcome));
        self.plugin.settle_cycle_ends(&self.host);
    }
    fn lines(&self) -> Vec<String> {
        self.host.sent.lock().unwrap().iter().map(|(_, l)| l.clone()).collect()
    }
    fn logged(&self, event: &str) -> Vec<String> {
        self.host.logged.lock().unwrap().iter().filter(|(e, _)| e == event).map(|(_, l)| l.clone()).collect()
    }
}

/// The run that timed out at the prompt is followed by one that types
/// the same conversation's resume line for P11, with the switch's own
/// word, and the relaunch is logged with its outcome.
#[test]
fn the_pane_gets_claude_back_on_the_target_with_the_same_conversation() {
    let mut s = switched("target");
    let step = at(&s.labels, "fresh_prompt");
    s.ends(OpOutcome::TimedOut { step, label: "fresh_prompt" });
    let lines = s.lines();
    assert_eq!(lines.len(), 2, "the switch, then one relaunch: {lines:?}");
    let again = &lines[1];
    assert!(again.contains(".claude-profile-11") && again.contains(&format!("--resume {UUID}")), "{again}");
    assert!(again.contains("--model 'claude-opus-5-5'") && again.contains("'switched'"), "{again}");
    let said = s.logged("cycle.relaunch");
    assert!(said.len() == 1 && said[0].contains("on P11"), "{said:?}");
    // the relaunch itself ends; it is logged and nothing more is started
    s.ends(OpOutcome::Done);
    assert_eq!(s.lines().len(), 2);
    assert_eq!(s.logged("cycle.relaunch_done").len(), 1);
}

/// Past the line the target is what failed, so claude goes back to P12
/// and is told the switch did not happen; a relaunch that fails too is
/// logged and not tried again.
#[test]
fn the_pane_gets_claude_back_on_the_source_once_the_target_failed() {
    let mut s = switched("source");
    let step = at(&s.labels, "await_process");
    s.ends(OpOutcome::TimedOut { step, label: "await_process" });
    let lines = s.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(lines[1].contains(".claude-profile-12") && lines[1].contains(&format!("--resume {UUID}")), "{}", lines[1]);
    assert!(lines[1].contains("P11") && !lines[1].contains("'switched'"), "{}", lines[1]);
    s.ends(OpOutcome::TimedOut { step: 3, label: "fresh_prompt" });
    assert_eq!(s.lines().len(), 2, "one relaunch per switch");
    assert_eq!(s.logged("cycle.relaunch_failed").len(), 1);
}

/// A switch that ended with claude up starts nothing.
#[test]
fn a_switch_that_ended_drawn_late_starts_nothing() {
    let mut s = switched("late");
    let step = at(&s.labels, "first_frame");
    s.ends(OpOutcome::DrawnLate { step, label: "first_frame", skipped: vec![] });
    assert_eq!(s.lines().len(), 1);
    assert!(s.logged("cycle.relaunch").is_empty());
}
