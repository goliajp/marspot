//! The kimi plugin keeps track of every kimi on the machine, in a pane
//! or not.  While one exists it is ticked on its cadence; once none is
//! left and a tick has found none, it is not ticked until the observer
//! sees a kimi again.  The kimi is a stand-in built here, a program
//! named kimi that waits: a renamed copy of a system binary is killed
//! by the system as it starts and never shows in the process table.
//!
//! Every judgement is on the registry's own clock: when it says the
//! plugin is due, and whether a pass at a known moment ticked it.  How
//! late the test's thread wakes changes no outcome.

use std::path::Path;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use marspot_term::test_env::{EnvGuard, TempDir};

use crate::observe::{self, NOW};
use crate::plugins::host::ShellPluginHost;
use crate::plugins::l3_support_tests::until;
use crate::plugins::PluginRegistry;

/// The kimi plugin's cadence, the other agents' plugins' too.
const CADENCE: Duration = Duration::from_secs(2);

/// The stand-in, ended and reaped however the test ends: a zombie keeps
/// its name in the process table.
struct StandIn(Child);

impl Drop for StandIn {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn stand_in(dir: &Path) -> StandIn {
    let src = dir.join("wait.c");
    std::fs::write(&src, "#include <unistd.h>\nint main(void) { for (;;) pause(); }\n").unwrap();
    let bin = dir.join("kimi");
    assert!(Command::new("cc").arg("-o").arg(&bin).arg(&src).status().unwrap().success(), "the stand-in builds");
    StandIn(Command::new(&bin).spawn().unwrap())
}

/// The pids of the kimis in an observation no older than [`NOW`].
fn kimis() -> Vec<i32> {
    observe::shared().fresh(NOW).table.rows().iter().filter(|r| super::looks_like_kimi(r)).map(|r| r.pid).collect()
}

fn last_tick(reg: &PluginRegistry) -> Instant {
    reg.slots[0].last_tick
}

/// One pass of the supervisor; whether it ticked kimi, and a moment no
/// earlier than the pass read its clock.
fn pass(reg: &mut PluginRegistry, host: &ShellPluginHost) -> (bool, Instant) {
    let before = last_tick(reg);
    reg.tick_all_with(host);
    (last_tick(reg) != before, Instant::now())
}

fn sleep_until(t: Instant) {
    std::thread::sleep(t.saturating_duration_since(Instant::now()));
}

/// The observer's count of walks that changed what a pass acts on, past
/// `from`: a kimi started or gone anywhere is one.
fn knocked_since(from: u64, what: &str) {
    until(what, || (observe::changes() > from).then_some(()));
}

/// With no kimi the plugin is due no more: a pass later than its cadence
/// would have it, reading a fresh observation, leaves it alone.
fn rests(reg: &mut PluginRegistry, host: &ShellPluginHost) {
    assert_eq!(reg.next_due(), None, "a tick found no kimi and none is on the machine: no tick is due");
    sleep_until(last_tick(reg) + CADENCE * 3 / 2);
    assert!(kimis().is_empty(), "a kimi appeared on the machine; the test needs the runner to itself");
    let (ticked, _) = pass(reg, host);
    assert!(!ticked, "ticked with no kimi on the machine, half an interval past the cadence");
    assert_eq!(reg.next_due(), None);
}

#[test]
fn kimi_ticks_on_its_cadence_while_a_kimi_exists_and_rests_while_none_does() {
    let dir = TempDir::new("kimi-cadence");
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state")).set("HOME", dir.join("home")).set("MARSPOT_DEV_SANDBOX", "1");
    std::fs::create_dir_all(dir.join("home")).unwrap();
    let host = ShellPluginHost::new();
    let mut reg = PluginRegistry::new();
    reg.register(Box::new(super::KimiPlugin::new()));
    assert_eq!(Duration::from_millis(u64::from(reg.slots[0].metadata.tick_interval_ms)), CADENCE);
    reg.init_all_with(&host);
    reg.start_all_with(&host);
    let found = kimis();
    assert!(found.is_empty(), "kimis {found:?} already on the machine; the test needs the runner to itself");

    // none: the first tick is due as for every plugin, finds no kimi, and
    // no tick is due after it
    let due = reg.next_due().expect("the first tick is due");
    sleep_until(due);
    assert!(pass(&mut reg, &host).0, "the first tick, at its moment");
    rests(&mut reg, &host);

    // a kimi starts: the observer knocks, and from then on the plugin is
    // due an interval after each tick and ticked when it is due
    let changes = observe::changes();
    let kimi = stand_in(dir.path());
    let pid = kimi.0.id() as i32;
    until("the observer to see the stand-in kimi", || kimis().contains(&pid).then_some(()));
    knocked_since(changes, "the knock for the kimi that started");
    let mut ticks = Vec::new();
    for n in 0..4 {
        let due = reg.next_due().expect("a kimi on the machine: due on the cadence");
        assert_eq!(due, last_tick(&reg) + CADENCE, "tick {n} is due one interval after the last");
        if n > 0 {
            let (ticked, after) = pass(&mut reg, &host);
            if after < due {
                assert!(!ticked, "tick {n} came before its interval was up");
            }
        }
        sleep_until(due);
        let (ticked, _) = pass(&mut reg, &host);
        assert!(ticked, "tick {n} was due and the pass did not tick kimi");
        ticks.push(last_tick(&reg));
    }
    let gaps: Vec<Duration> = ticks.windows(2).map(|w| w[1] - w[0]).collect();
    eprintln!("kimi cadence: gaps between ticks with a kimi on the machine {gaps:?}");
    assert!(gaps.iter().all(|g| *g >= CADENCE), "ticks closer than the cadence: {gaps:?}");

    // the kimi ends: the observer knocks, one more tick finds none, and
    // the plugin rests again
    let changes = observe::changes();
    drop(kimi);
    until("the observer to see the stand-in gone", || (!kimis().contains(&pid)).then_some(()));
    knocked_since(changes, "the knock for the kimi that ended");
    let due = reg.next_due().expect("the last tick saw a kimi: one more is due to find it gone");
    assert_eq!(due, last_tick(&reg) + CADENCE);
    sleep_until(due);
    assert!(pass(&mut reg, &host).0, "the tick that finds the kimi gone");
    rests(&mut reg, &host);
    reg.stop_all_with(&host);
}
