//! A switch that ends with claude gone starts the same conversation
//! again: pane 430 on 2026-12-10, whose switch to P11 timed out at the
//! wait for the shell's prompt and left the pane at a bare shell.

use super::*;
use crate::plugins::claudecode::cycle_relaunch::{After, Pane, after_switch, named, relaunch_word};
use crate::plugins::pty_op::OpOutcome;

#[path = "relaunch_pane_now.rs"]
mod relaunch_pane_now;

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
    home: TestHome,
    host: FakeHost,
    plugin: ClaudecodePlugin,
    labels: Vec<&'static str>,
}

/// Profile `n` with an address and a stored login: signed in.
fn sign_in(home: &TestHome, n: u8) {
    fs::write(home.join(format!(".claude-profile-{n}/.claude.json")), format!("{{\"oauthAccount\":{{\"emailAddress\":\"p{n}@example.com\"}}}}")).unwrap();
    store_login(&home.join(""), n);
}

/// Pane 7 switched from `from` (`config`: its `CLAUDE_CONFIG_DIR`, none
/// for plain `claude`) to P11 on that conversation, its run not ended
/// yet; the pane, when looked at, is at its shell.  P11 is signed in
/// when `signed`.
fn switched_from(tag: &str, from: u8, config: Option<&str>, signed: bool) -> Switched {
    let home = TestHome::new(&format!("cc-relaunch-{tag}"));
    for n in [11u8, 12] {
        fs::create_dir_all(home.join(format!(".claude-profile-{n}/sessions"))).unwrap();
    }
    if signed {
        sign_in(&home, 11);
    }
    let host = FakeHost::new(home.join("state"));
    let mut plugin = ClaudecodePlugin::new();
    plugin.shelld = Some(Arc::new(ShelldClient::new(None)));
    plugin.relaunch.pane = |_, _| Pane::Shell(4200);
    let meta = BindMeta {
        bound_by: "test",
        profile_num: from,
        config_dir: config.map(|c| home.join(c).to_string_lossy().into_owned()),
        uuid: UUID.to_string(),
        claude: live_claude(),
        project_basename: String::new(),
        project_dir: None,
        refused_at: None,
        transcript_at: SystemTime::now(),
        has_transcript: true,
    };
    let mut s = Switched { home, host, plugin, labels: Vec::new() };
    s.switch(meta);
    s.labels = s.host.submitted.lock().unwrap()[0].1.clone();
    s
}

fn switched(tag: &str) -> Switched {
    switched_from(tag, 12, Some(".claude-profile-12"), true)
}

impl Switched {
    fn switch(&mut self, meta: BindMeta) {
        let say = Some("switched".to_string());
        assert!(self.plugin.start_profile_cycle_to(&self.host, 7, meta, 11, say, known(), marspot_agent::switch::rules::Leave::Asked));
    }
    /// Run `run` (the first switch is 1) ends with `outcome`.
    fn ends(&mut self, run: u64, outcome: OpOutcome) {
        self.plugin.relaunch.ends.lock().unwrap().push((run, outcome));
        self.plugin.settle_cycle_ends(&self.host);
    }
    fn at(&self, label: &str) -> usize {
        at(&self.labels, label)
    }
    fn lines(&self) -> Vec<String> {
        self.host.sent.lock().unwrap().iter().map(|(_, l)| l.clone()).collect()
    }
    fn submitted(&self, n: usize) -> Vec<&'static str> {
        self.host.submitted.lock().unwrap()[n].1.clone()
    }
    fn logged(&self, event: &str) -> Vec<String> {
        self.host.logged.lock().unwrap().iter().filter(|(e, _)| e == event).map(|(_, l)| l.clone()).collect()
    }
    fn moved(&mut self) -> Vec<(Option<u8>, String)> {
        let now = rooms::unix_now();
        let events = self.plugin.alloc_moved.log().read_since(now - 600, now + 600);
        events.into_iter().filter(|e| e.kind == "moved").map(|e| (e.profile, e.detail)).collect()
    }
}

/// The run that timed out at the prompt is followed by one that types
/// the same conversation's resume line for P11, with the switch's own
/// word, and gives back what the person had typed; the relaunch is
/// logged with its outcome.
#[test]
fn the_pane_gets_claude_back_on_the_target_with_the_same_conversation() {
    let mut s = switched("target");
    let step = s.at("fresh_prompt");
    s.ends(1, OpOutcome::TimedOut { step, label: "fresh_prompt" });
    let lines = s.lines();
    assert_eq!(lines.len(), 2, "the switch, then one relaunch: {lines:?}");
    let again = &lines[1];
    assert!(again.contains(".claude-profile-11") && again.contains(&format!("--resume {UUID}")), "{again}");
    assert!(again.contains("--model 'claude-opus-5-5'") && again.contains("'switched'"), "{again}");
    assert_eq!(s.submitted(1).last(), Some(&"restore_composer"), "the half-written sentence goes back");
    let said = s.logged("cycle.relaunch");
    assert!(said.len() == 1 && said[0].contains("on P11"), "{said:?}");
    assert!(s.moved().is_empty(), "on the target nothing is corrected");
    // the relaunch itself ends; it is logged and nothing more is started
    s.ends(2, OpOutcome::Done);
    assert_eq!(s.lines().len(), 2);
    assert_eq!(s.logged("cycle.relaunch_done").len(), 1);
}

/// Past the line the target is what failed, so claude goes back to P12
/// with the directory it ran with and is told the switch did not
/// happen.  What named P11 is corrected: a `moved` fact back after the
/// one the switch wrote, the stranded tally's target and the person's
/// pick.  A relaunch that fails too is logged and not tried again.
#[test]
fn the_pane_gets_claude_back_on_the_source_once_the_target_failed() {
    let mut s = switched("source");
    // the fact the switch's caller wrote for it
    s.plugin.record_moved(&s.host, 7, 12, 11, crate::plugins::allocation::Class::Plain, "badge", None, None);
    let picked = rooms::unix_now();
    s.plugin.picked_by_hand(&s.host, 7, picked, Some(11));
    s.plugin.stranded.entry(7).or_default().last_target = Some(11);
    let step = s.at("await_process");
    s.ends(1, OpOutcome::TimedOut { step, label: "await_process" });
    let lines = s.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    let dir = s.home.join(".claude-profile-12");
    assert!(lines[1].contains(&format!("CLAUDE_CONFIG_DIR='{}'", dir.display())) && lines[1].contains(&format!("--resume {UUID}")), "{}", lines[1]);
    assert!(lines[1].contains("P11") && !lines[1].contains("'switched'"), "{}", lines[1]);
    let facts = vec![(Some(11), "from=P12 why=badge".to_string()), (Some(12), "from=P11 why=relaunch".to_string())];
    assert_eq!(s.moved(), facts, "a correcting fact after the first one, which is kept");
    assert_eq!(s.plugin.stranded.get(&7).and_then(|t| t.last_target), Some(12));
    let picks = fs::read_to_string(s.home.join("state").join("manual_pick.tsv")).unwrap();
    assert!(picks.starts_with(&format!("7\t{picked}\t1\t12\t")), "{picks}");
    s.ends(2, OpOutcome::TimedOut { step: 3, label: "fresh_prompt" });
    assert_eq!(s.lines().len(), 2, "one relaunch per switch");
    assert_eq!(s.logged("cycle.relaunch_failed").len(), 1);
}

/// Plain `claude` ran with no `CLAUDE_CONFIG_DIR`: back on it, the line
/// sets none, rather than a `.claude-profile-0` that holds no login.
#[test]
fn a_plain_claude_goes_back_without_a_config_dir() {
    let mut s = switched_from("plain", 0, None, true);
    let step = s.at("first_frame");
    s.ends(1, OpOutcome::TimedOut { step, label: "first_frame" });
    let lines = s.lines();
    assert_eq!(lines.len(), 2, "{lines:?}");
    assert!(!lines[1].contains("CLAUDE_CONFIG_DIR") && lines[1].contains(&format!("--resume {UUID}")), "{}", lines[1]);
}

/// A source whose environment was not read is not known: claude goes to
/// the target if it can take it, else nothing is typed and that is said.
#[test]
fn an_unknown_source_is_never_guessed() {
    let mut s = switched_from("unknown", PROFILE_UNKNOWN, None, true);
    let step = s.at("await_process");
    s.ends(1, OpOutcome::Failed { step, label: "await_process", err: "gone".into() });
    let lines = s.lines();
    assert!(lines.len() == 2 && lines[1].contains(".claude-profile-11"), "{lines:?}");
    assert!(s.moved().is_empty());

    drop(s);
    let mut s = switched_from("unknown-out", PROFILE_UNKNOWN, None, false);
    let step = s.at("await_process");
    s.ends(1, OpOutcome::Failed { step, label: "await_process", err: "gone".into() });
    assert_eq!(s.lines().len(), 1);
    assert_eq!(s.logged("cycle.relaunch_nowhere").len(), 1);
}

/// A source on its own unrecognised directory has no number: claude
/// goes back on that directory and no fact or lease names a number,
/// but the stranded tally and the pick let go of the target all the
/// same; badge and logs say `P?`, never 255.
#[test]
fn an_unnumbered_source_goes_back_and_lets_go_of_the_target() {
    let mut s = switched_from("unnumbered", PROFILE_UNKNOWN, Some("work/alt"), true);
    let picked = rooms::unix_now();
    s.plugin.picked_by_hand(&s.host, 7, picked, Some(11));
    s.plugin.stranded.entry(7).or_default().last_target = Some(11);
    let step = s.at("await_process");
    s.ends(1, OpOutcome::TimedOut { step, label: "await_process" });
    let lines = s.lines();
    let dir = s.home.join("work/alt");
    assert!(lines.len() == 2 && lines[1].contains(&format!("CLAUDE_CONFIG_DIR='{}'", dir.display())), "{lines:?}");
    assert!(s.moved().is_empty(), "no number to name");
    assert_eq!(s.plugin.stranded.get(&7).and_then(|t| t.last_target), Some(PROFILE_UNKNOWN), "the move not landed is the one back");
    let picks = fs::read_to_string(s.home.join("state").join("manual_pick.tsv")).unwrap();
    assert!(picks.starts_with(&format!("7\t{picked}\t1\t{PROFILE_UNKNOWN}\t")), "{picks}");
    let said = s.logged("cycle.relaunch");
    assert!(said.len() == 1 && said[0].contains("switch P? → P11") && said[0].contains("on P?") && !said[0].contains("255"), "{said:?}");
    assert_eq!(named(PROFILE_UNKNOWN), "P?", "the badge's word");
}

/// A login under way on the target sends claude back to the source; one
/// in the pane itself types nothing at all.
#[test]
fn a_login_keeps_the_relaunch_off_its_account() {
    let mut s = switched("login-target");
    s.plugin.rules.logins.start(9, 11, rooms::unix_now());
    let step = s.at("fresh_prompt");
    s.ends(1, OpOutcome::TimedOut { step, label: "fresh_prompt" });
    let lines = s.lines();
    assert!(lines.len() == 2 && lines[1].contains(".claude-profile-12"), "{lines:?}");

    drop(s);
    let mut s = switched("login-pane");
    s.plugin.rules.logins.start(7, 12, rooms::unix_now());
    let step = s.at("fresh_prompt");
    s.ends(1, OpOutcome::TimedOut { step, label: "fresh_prompt" });
    assert_eq!(s.lines().len(), 1);
    assert_eq!(s.logged("cycle.relaunch_held").len(), 1);
}

/// A claude in the pane, the old one or a new one, or a closed pane:
/// nothing typed, and no relaunch logged.
#[test]
fn a_pane_with_claude_or_gone_gets_nothing() {
    let mut s = switched("late");
    let step = s.at("first_frame");
    s.ends(1, OpOutcome::DrawnLate { step, label: "first_frame", skipped: vec![] });
    assert_eq!(s.lines().len(), 1);

    drop(s);
    let mut s = switched("alive");
    s.plugin.relaunch.pane = |_, _| Pane::Claude;
    s.ends(1, OpOutcome::Cancelled("escape"));
    let step = s.at("first_frame");
    s.switch_again_and_end(OpOutcome::TimedOut { step, label: "first_frame" });
    assert_eq!(s.lines().len(), 2, "the two switches only");
    assert!(s.logged("cycle.relaunch").is_empty());
    assert_eq!(s.logged("cycle.relaunch_not_needed").len(), 2);

    drop(s);
    let mut s = switched("closed");
    s.ends(1, OpOutcome::Cancelled("pane closed"));
    assert_eq!(s.lines().len(), 1);
    assert!(s.logged("cycle.relaunch").is_empty());
}

impl Switched {
    fn switch_again_and_end(&mut self, outcome: OpOutcome) {
        let meta = self.plugin_meta();
        self.switch(meta);
        self.ends(2, outcome);
    }
    fn plugin_meta(&self) -> BindMeta {
        BindMeta {
            bound_by: "test",
            profile_num: 12,
            config_dir: Some(self.home.join(".claude-profile-12").to_string_lossy().into_owned()),
            uuid: UUID.to_string(),
            claude: live_claude(),
            project_basename: String::new(),
            project_dir: None,
            refused_at: None,
            transcript_at: SystemTime::now(),
            has_transcript: true,
        }
    }
}

/// Two switches queued on the pane: the first ends with claude gone
/// while the second is still to run, and nothing is typed until the
/// second reports; it failed before taking anything down, and the pane
/// gets the one relaunch the first asked for.
#[test]
fn a_second_switch_queued_on_the_pane_is_waited_for() {
    let mut s = switched("queued");
    let meta = s.plugin_meta();
    s.switch(meta);
    let step = s.at("fresh_prompt");
    s.ends(1, OpOutcome::TimedOut { step, label: "fresh_prompt" });
    assert_eq!(s.lines().len(), 2, "the two switches, nothing yet");
    let step = s.at("shell_back");
    s.ends(2, OpOutcome::Failed { step, label: "shell_back", err: "held".into() });
    let lines = s.lines();
    assert!(lines.len() == 3 && lines[2].contains(".claude-profile-11"), "{lines:?}");
    assert_eq!(s.logged("cycle.relaunch").len(), 1);
    s.ends(3, OpOutcome::Done);
    assert_eq!(s.logged("cycle.relaunch_done").len(), 1, "the relaunch's own end is told apart");
}
