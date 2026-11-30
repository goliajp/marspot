//! The shell's clock and plugins left idle: the first-party plugins as
//! the shell registers them, with a kept pane, a last session each for
//! gemini and kimi and a stand-in kimi on the machine, driven by the
//! clock the way the main thread drives them.  Every pass is one the
//! clock or a knock asked for; the test counts them and the process's
//! CPU time.

use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use marspot::app::EventProxy;
use marspot_term::kept_panes::{self, Kept};
use marspot_term::test_env::{EnvGuard, TempDir};

use super::Pump;
use crate::plugins::host::ShellPluginHost;
use crate::plugins::PluginRegistry;

/// Clock fires and knocks, counted for a test to wait on.
pub(crate) struct Wakes {
    n: Mutex<(u64, u64)>,
    cv: Condvar,
}

pub(crate) static WAKES: Wakes = Wakes { n: Mutex::new((0, 0)), cv: Condvar::new() };

impl Wakes {
    pub(crate) fn note(&self, fired: bool) {
        let mut g = self.n.lock().unwrap_or_else(PoisonError::into_inner);
        if fired { g.0 += 1 } else { g.1 += 1 }
        self.cv.notify_all();
    }

    fn now(&self) -> (u64, u64) {
        *self.n.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The counts once they differ from `seen`, or at `until`.
    fn wait(&self, seen: (u64, u64), until: Instant) -> (u64, u64) {
        let g = self.n.lock().unwrap_or_else(PoisonError::into_inner);
        let left = until.saturating_duration_since(Instant::now());
        *self.cv.wait_timeout_while(g, left, |n| *n == seen).unwrap_or_else(PoisonError::into_inner).0
    }
}

/// User and system CPU time of this process so far.
fn cpu() -> Duration {
    // SAFETY: an all-zero rusage is a valid value, filled in by the call.
    let mut u: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: `u` is ours to write.
    assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut u) }, 0);
    let tv = |t: libc::timeval| Duration::from_secs(t.tv_sec as u64) + Duration::from_micros(t.tv_usec as u64);
    tv(u.ru_utime) + tv(u.ru_stime)
}

const WINDOW: Duration = Duration::from_secs(20);
/// Awake with nothing due the clock beats once a second, and a plugin
/// on its cadence is due every two: an idle window costs at most one
/// pass a second, knocks included.  The loop this guards against ran a
/// thousand.
const MOST_PASSES: u64 = WINDOW.as_secs();
/// 1% of one core over the window.
const MOST_CPU: Duration = Duration::from_millis(WINDOW.as_millis() as u64 / 100);

fn sandbox(dir: &TempDir) -> EnvGuard {
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state")).set("HOME", dir.join("home")).set("MARSPOT_DEV_SANDBOX", "1");
    std::fs::create_dir_all(dir.join("home/.kimi-code-profile-3")).unwrap();
    // a kept kimi pane whose session is gone: the keeper tries to open it again
    kept_panes::keep(Kept { name: Some("legal".into()), cwd: "/w/roles/legal".into(), agent: "kimi".into(), profile: Some(3), model: None, sid: Some(77), extra: Default::default() }).unwrap();
    let home = dir.join("home").to_string_lossy().into_owned();
    for (agent, sid, session) in [("gemini", 78, "11111111-2222-4333-8444-555555555555"), ("kimi", 79, "session-79")] {
        let d = dir.join("state/plugins").join(agent);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("last_bound.tsv"), format!("{sid}\t{session}\t1\t1\t{home}\t/w/proj\t\n")).unwrap();
    }
    env
}

/// A process named as kimi is, so the kimi plugin keeps ticking on its cadence.
fn stand_in_kimi(dir: &TempDir) -> std::process::Child {
    let bin = dir.join("kimi");
    std::fs::copy("/bin/sleep", &bin).unwrap();
    std::process::Command::new(bin).arg("60").spawn().unwrap()
}

#[test]
fn an_idle_shell_with_kept_panes_and_cold_restores_rests_between_passes() {
    let dir = TempDir::new("idle-pump");
    let _env = sandbox(&dir);
    let mut kimi = stand_in_kimi(&dir);
    let host = ShellPluginHost::new();
    let mut reg = PluginRegistry::new();
    for p in crate::shell_new::first_party_plugins() {
        reg.register(p);
    }
    reg.init_all_with(&host);
    reg.start_all_with(&host);
    let mut pump = Pump::start_with(EventProxy::new(), Duration::from_millis(crate::REDRAW_INTERVAL_MS));
    let (cpu0, start) = (cpu(), Instant::now());
    let end = start + WINDOW;
    let (first, mut seen, mut passes) = (WAKES.now(), WAKES.now(), 0u64);
    // a loop is plain after a few thousand passes; no need to run it the whole window
    while Instant::now() < end && passes < 5000 {
        let got = WAKES.wait(seen, end);
        if got == seen {
            break;
        }
        let knocked = got.1 != seen.1;
        seen = got;
        passes += 1;
        reg.tick_all_with(&host);
        pump.settle(Instant::now(), knocked, false, reg.next_due());
    }
    let (spent, took) = (cpu() - cpu0, start.elapsed());
    reg.stop_all_with(&host);
    kimi.kill().unwrap();
    kimi.wait().unwrap();
    let (fires, knocks) = (seen.0 - first.0, seen.1 - first.1);
    eprintln!("idle pump: {passes} passes ({fires} clock fires, {knocks} knocks) and {spent:?} cpu in {took:?}");
    assert!(passes <= MOST_PASSES, "{passes} passes in {took:?}: the clock does not rest (at most {MOST_PASSES})");
    assert!(spent <= MOST_CPU, "{spent:?} cpu in {took:?}: more than 1% of a core");
}
