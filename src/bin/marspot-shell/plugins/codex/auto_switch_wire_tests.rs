//! The allocation's codex moves put through the menu's switch: rehearsed
//! by default, each refusal said with its reason, and every line it
//! writes read back to the same decision.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use super::super::auto_switch::{Want, replay};
use super::super::pane::PaneCodex;
use super::super::CodexPlugin;
use super::RECHECK_S;
use crate::plugins::peerbus::moving::{self, Ask, Held, Listener, Released, Verdict};
use crate::plugins::peerbus::{publish_threads, ThreadView};
use crate::plugins::{pty_op, LogLevel, PluginError, PluginHost};
use marspot::pidtree::ProcId;
use marspot::settings::{AgentAllocation, Settings};
use marspot_term::test_env::{EnvGuard, TempDir};

const THREAD: &str = "01a133f4-8e7b-7331-9630-9c40ff4b467f";
const SID: u64 = 487;
const CODEX: ProcId = ProcId { pid: i32::MAX, start_us: 1 };
const NOW: i64 = 1_795_900_000;
const WANT: Want = Want { sid: SID, from: 2, to: 1, why: "out" };

#[derive(Default)]
struct Host {
    logs: Mutex<Vec<(String, String)>>,
    submitted: Mutex<Vec<&'static str>>,
    /// Every op is refused, as a pane gone from under its op would be.
    refuse: AtomicBool,
}

impl PluginHost for Host {
    fn state_dir(&self) -> Result<PathBuf, PluginError> {
        Ok(std::env::temp_dir())
    }
    fn log(&self, _l: LogLevel, t: &str, m: &str) {
        self.logs.lock().unwrap().push((t.to_string(), m.to_string()));
    }
    fn submit_pty_op_at(&self, _sid: u64, op: pty_op::PtyOp, _start_at: usize) -> Result<(), PluginError> {
        if self.refuse.load(Ordering::Relaxed) {
            return Err(PluginError::Other("refused here".into()));
        }
        self.submitted.lock().unwrap().push(op.name);
        Ok(())
    }
}

impl Host {
    /// The messages logged under `tag` since the last `said`.
    fn logged(&self, tag: &str) -> Vec<String> {
        self.logs.lock().unwrap().iter().filter(|(t, _)| t == tag).map(|(_, m)| m.clone()).collect()
    }

    /// The lines said since the last call, the pane prefix cut off.
    fn said(&self) -> Vec<String> {
        let prefix = format!("sid={SID} from=P2 ");
        std::mem::take(&mut *self.logs.lock().unwrap()).into_iter().filter(|(t, _)| t == "codex.auto_switch").map(|(_, m)| m.strip_prefix(&prefix).expect("the pane and where it is").to_string()).collect()
    }
}

struct World {
    home: TempDir,
    _env: EnvGuard,
    plugin: CodexPlugin,
    host: Host,
    asks: Listener,
    _turn: std::sync::MutexGuard<'static, ()>,
}

/// A codex pane on P2 running `argv`, its thread known to peerbus when
/// `bound`, the two homes' locks one directory when `shared`.
fn world(mode: AgentAllocation, argv: &[&str], bound: bool, shared: bool) -> World {
    let turn = moving::test_turn();
    let home = TempDir::new("codex-auto-switch");
    let locks = home.path().join(".codex-shared/thread-writer-locks");
    std::fs::create_dir_all(&locks).unwrap();
    for n in [1, 2] {
        let h = home.path().join(format!(".codex-profile-{n}"));
        std::fs::create_dir_all(&h).unwrap();
        if shared {
            std::os::unix::fs::symlink(&locks, h.join("thread-writer-locks")).unwrap();
        } else {
            std::fs::create_dir_all(h.join("thread-writer-locks")).unwrap();
        }
    }
    let mut env = EnvGuard::new();
    env.set("HOME", home.path()).set("MARSPOT_STATE_DIR", home.join("state"));
    let mut s = Settings::default();
    s.sched.codex = mode;
    marspot::settings::set_for_test(s);
    let mut plugin = CodexPlugin::new();
    let argv = Some(argv.iter().map(|a| a.to_string()).collect());
    plugin.panes.insert(SID, PaneCodex { codex: CODEX, shell_pid: i32::MAX, profile: Some(2), argv });
    let mut views = HashMap::new();
    if bound {
        let h = home.path().join(".codex-profile-2");
        views.insert(SID, ThreadView { codex: CODEX, home: h, thread: THREAD.into(), idle: true, turn_running: false, ends: Default::default() });
    }
    publish_threads(views);
    let asks = Listener::connect();
    moving::probes();
    World { home, _env: env, plugin, host: Host::default(), asks, _turn: turn }
}

impl World {
    fn pass(&mut self, wants: Option<Vec<Want>>, now: i64) -> Vec<String> {
        self.plugin.auto_switch(&self.host, wants, now);
        self.host.said()
    }
}

/// Every line read back gives the decision it says.
fn replays(lines: &[String]) {
    for l in lines {
        let (written, again) = replay(l).unwrap_or_else(|| panic!("not a record: {l}"));
        assert_eq!(written, again, "{l}");
    }
}

#[test]
fn codex_auto_switch_rehearses_by_default_and_switches_nothing() {
    assert_eq!(Settings::default().sched.codex, AgentAllocation::DryRun);
    let mut w = world(AgentAllocation::DryRun, &["codex"], true, true);
    assert_eq!(w.pass(Some(vec![WANT]), NOW), Vec::<String>::new(), "nothing said before peerbus answers");
    assert_eq!(w.asks.next(), Some(Ask::Probe { sid: SID, codex: CODEX }), "peerbus is asked, not told to move");
    moving::post_probe(SID, CODEX, None);
    let said = w.pass(None, NOW + 1);
    assert_eq!(said, ["to=P1 why=out mode=dryrun thread=1 argv=1 switching=0 cool_down=0 told=0 locks=1 held=- decision=switch"]);
    replays(&said);
    assert_eq!(w.asks.next(), None, "no move asked for");
    assert!(w.host.submitted.lock().unwrap().is_empty(), "no op");
    // the same move wanted again is not looked at again
    assert!(w.pass(Some(vec![WANT]), NOW + 2 * RECHECK_S).is_empty());
    assert_eq!(w.asks.next(), None);
    // a move to another account is a new one: there is no P3 home to share locks with
    let said = w.pass(Some(vec![Want { to: 3, ..WANT }]), NOW + 3 * RECHECK_S);
    assert!(said.len() == 1 && said[0].starts_with("to=P3 ") && said[0].ends_with("decision=held:locks_not_shared"), "{said:?}");
}

#[test]
fn codex_auto_switch_says_each_local_refusal_once_with_its_reason() {
    let cases: [(&[&str], bool, bool, &str); 3] = [
        (&["codex", "--yolo"], true, true, "custom_command"),
        (&["codex"], false, true, "thread_unknown"),
        (&["codex"], true, false, "locks_not_shared"),
    ];
    let mut all = Vec::new();
    for (argv, bound, shared, why) in cases {
        let mut w = world(AgentAllocation::DryRun, argv, bound, shared);
        let said = w.pass(Some(vec![WANT]), NOW);
        assert_eq!(said.len(), 1, "{why}: {said:?}");
        assert!(said[0].ends_with(&format!(" held=? decision=held:{why}")), "{}", said[0]);
        assert_eq!(w.asks.next(), None, "{why}: peerbus is not asked");
        assert!(w.pass(None, NOW + 1).is_empty(), "{why}: not due again yet");
        assert!(w.pass(None, NOW + RECHECK_S).is_empty(), "{why}: looked at again, the same refusal is not said again");
        all.extend(said);
    }
    replays(&all);
}

#[test]
fn codex_auto_switch_says_why_peerbus_held_and_asks_again_a_minute_later() {
    let mut w = world(AgentAllocation::DryRun, &["codex"], true, true);
    let mut all = Vec::new();
    let mut now = NOW;
    w.pass(Some(vec![WANT]), now);
    for (held, word) in [(Held::Busy, "busy"), (Held::ChildRunning, "sub_agent"), (Held::Queued, "queued")] {
        assert_eq!(w.asks.next(), Some(Ask::Probe { sid: SID, codex: CODEX }), "{word}");
        moving::post_probe(SID, CODEX, Some(held));
        let said = w.pass(None, now + 1);
        assert_eq!(said.len(), 1, "{word}: {said:?}");
        assert!(said[0].ends_with(&format!(" held={word} decision=held:{word}")), "{}", said[0]);
        assert!(w.pass(None, now + RECHECK_S - 1).is_empty() && w.asks.next().is_none(), "{word}: not asked again within the minute");
        now += RECHECK_S + 1;
        w.pass(None, now);
        all.extend(said);
    }
    replays(&all);
    // the allocation no longer wants it: nothing more is asked
    w.asks.next();
    assert!(w.pass(Some(Vec::new()), now + 2 * RECHECK_S).is_empty());
    assert_eq!(w.asks.next(), None);
}

#[test]
fn codex_auto_switch_live_uses_the_menus_switch() {
    let mut w = world(AgentAllocation::Live, &["codex", "resume", THREAD], true, true);
    w.pass(Some(vec![WANT]), NOW);
    assert_eq!(w.asks.next(), Some(Ask::Begin { sid: SID, codex: CODEX, timed: false }), "untimed: peerbus checks idle, sub-agents and queue");
    moving::post(SID, CODEX, Verdict::Held(Held::Queued));
    w.plugin.follow_switches(&w.host);
    let held = w.host.said();
    assert_eq!(held, ["to=P1 why=out mode=live thread=1 argv=1 switching=0 cool_down=0 told=0 locks=1 held=queued decision=held:queued"]);
    assert_eq!(w.plugin.hint_for(SID), None, "a move nobody picked leaves the badge alone");
    w.pass(None, NOW + RECHECK_S);
    assert_eq!(w.asks.next(), Some(Ask::Begin { sid: SID, codex: CODEX, timed: false }), "asked again a minute later");
    let old = w.home.path().join(".codex-profile-2");
    moving::post(SID, CODEX, Verdict::Go { thread: THREAD.into(), home: old, released: Released(pty_op::Job::new()) });
    w.plugin.follow_switches(&w.host);
    let went = w.host.said();
    assert_eq!(went, ["to=P1 why=out mode=live thread=1 argv=1 switching=0 cool_down=0 told=0 locks=1 held=- decision=switch"]);
    assert_eq!(*w.host.submitted.lock().unwrap(), ["codex.profile_switch"], "the menu's own switch op");
    replays(&[held, went].concat());
    // a switch under way: the next look says so and asks nothing
    w.plugin.auto.pending.clear();
    let said = w.pass(Some(vec![WANT]), NOW + 2 * RECHECK_S);
    assert!(said[0].ends_with("held=? decision=held:switching"), "{said:?}");
}

fn go(w: &World) -> Verdict {
    Verdict::Go { thread: THREAD.into(), home: w.home.path().join(".codex-profile-2"), released: Released(pty_op::Job::new()) }
}

fn set_mode(mode: AgentAllocation) {
    let mut s = Settings::default();
    s.sched.codex = mode;
    marspot::settings::set_for_test(s);
}

#[test]
fn codex_auto_switch_records_a_probe_under_the_mode_it_was_sent_in() {
    let mut w = world(AgentAllocation::DryRun, &["codex"], true, true);
    w.pass(Some(vec![WANT]), NOW);
    assert_eq!(w.asks.next(), Some(Ask::Probe { sid: SID, codex: CODEX }));
    // turned live while peerbus answers: its answer is still a rehearsal's
    set_mode(AgentAllocation::Live);
    moving::post_probe(SID, CODEX, None);
    let said = w.pass(None, NOW + 1);
    assert_eq!(said, ["to=P1 why=out mode=dryrun thread=1 argv=1 switching=0 cool_down=0 told=0 locks=1 held=- decision=switch"]);
    assert_eq!(w.asks.next(), None, "no switch asked for");
    assert!(w.host.submitted.lock().unwrap().is_empty());
}

#[test]
fn codex_auto_switch_tries_a_failed_live_switch_again_a_minute_later() {
    let mut w = world(AgentAllocation::Live, &["codex"], true, true);
    w.host.refuse.store(true, Ordering::Relaxed);
    w.pass(Some(vec![WANT]), NOW);
    assert_eq!(w.asks.next(), Some(Ask::Begin { sid: SID, codex: CODEX, timed: false }));
    moving::post(SID, CODEX, go(&w));
    w.plugin.follow_switches(&w.host);
    assert_eq!(w.host.logged("codex.auto_switch.failed"), ["sid=487 why=switch_failed"]);
    let first = w.host.said();
    assert!(first.len() == 1 && first[0].ends_with("decision=switch"), "{first:?}");
    while w.asks.next().is_some() {}
    w.host.refuse.store(false, Ordering::Relaxed);
    assert!(w.pass(None, NOW + RECHECK_S - 1).is_empty() && w.asks.next().is_none(), "not within the minute");
    w.pass(None, NOW + RECHECK_S);
    assert_eq!(w.asks.next(), Some(Ask::Begin { sid: SID, codex: CODEX, timed: false }), "asked again");
    moving::post(SID, CODEX, go(&w));
    w.plugin.follow_switches(&w.host);
    assert_eq!(w.host.said(), first, "the second try is said too");
    assert_eq!(*w.host.submitted.lock().unwrap(), ["codex.profile_switch"]);
}

#[test]
fn codex_auto_switch_hears_of_a_switch_whose_codex_went_before_it_began() {
    let mut w = world(AgentAllocation::Live, &["codex"], true, true);
    w.pass(Some(vec![WANT]), NOW);
    assert_eq!(w.asks.next(), Some(Ask::Begin { sid: SID, codex: CODEX, timed: false }));
    w.plugin.panes.remove(&SID);
    moving::post(SID, CODEX, go(&w));
    w.plugin.follow_switches(&w.host);
    assert_eq!(w.host.logged("switch.no_pane").len(), 1);
    assert_eq!(w.host.logged("codex.auto_switch.failed"), ["sid=487 why=switch_failed"]);
    assert!(w.host.submitted.lock().unwrap().is_empty());
}

#[test]
fn codex_auto_switch_leaves_a_pane_the_credits_rule_has_told_it_moves() {
    use super::super::stop_paying::Order;
    let mut w = world(AgentAllocation::Live, &["codex"], true, true);
    let order = Order { sid: SID, from: 2, to: 3, before: None, plan_left_to: 0.5 };
    w.plugin.paying.told(order, NOW, Some(CODEX), Arc::new(AtomicBool::new(true)), &mut Vec::new());
    let said = w.pass(Some(vec![WANT]), NOW);
    assert_eq!(said, ["to=P1 why=out mode=live thread=1 argv=1 switching=0 cool_down=0 told=1 locks=1 held=? decision=held:stop_paying_told"]);
    replays(&said);
    assert_eq!(w.asks.next(), None, "neither peerbus nor the switch is asked");
    // the credits rule's move is over: the allocation's goes on
    w.plugin.paying.waiting.clear();
    w.pass(None, NOW + RECHECK_S);
    assert_eq!(w.asks.next(), Some(Ask::Begin { sid: SID, codex: CODEX, timed: false }));
}
