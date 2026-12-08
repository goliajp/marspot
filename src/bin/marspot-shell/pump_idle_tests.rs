//! The shell's clock and plugins left idle: the first-party plugins as
//! the shell registers them, with a kept pane and a last session each
//! for gemini and kimi, driven by the clock the way the main thread
//! drives them.  Every pass is one the clock or a knock asked for; the
//! test counts them, which plugins each one was for, the observer's
//! walks and the process's CPU time.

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
/// The end of the window, where no pass is due.  Awake, the only tick
/// still on a clock is peerbus's names check every 10 s, the next one 10 s
/// after the one in settling, past the window's end.  A clock beating
/// every 2 s shows here as 2 passes, one beating every second as 5.
const TAIL: Duration = Duration::from_secs(5);
/// Settling takes the first beat (1 s), claudecode's second tick (3 s),
/// kept's three ticks (4, 6, 8 s) and the names check (11 s), 6 passes;
/// at most one knock from kept's keeper thread per kept tick, 3 more; and
/// once per kept tick, a tick that comes before the keeper's news and
/// is repeated on the cadence, 3 more: 12, against 8 measured.
const MOST_SETTLING: usize = 12;
/// The observer, kept awake by the passes, walks the process table every
/// interval, started up to a quarter of it early after a slow walk: at
/// most one walk per three quarters of an interval, and one that was
/// already scheduled when the part began.
const fn most_walks(part: Duration) -> u64 {
    let shortest = crate::observe::INTERVAL.as_millis() as u64 * 3 / 4;
    part.as_millis() as u64 / shortest + 1
}
/// What one walk may cost per process on the host: twice the most
/// measured on the test runners, 8.2 us.  A walk reads every process, so
/// its cost follows the runner's process count, not the shell's state.
const WALK_PER_PROC: Duration = Duration::from_micros(17);
/// Settling's CPU besides the walks: twice the most measured, 53 ms.
const MOST_SETTLING_OWN_CPU: Duration = Duration::from_millis(106);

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

#[test]
fn an_idle_shell_with_kept_panes_and_cold_restores_rests_between_passes() {
    let dir = TempDir::new("idle-pump");
    let _env = sandbox(&dir);
    let host = ShellPluginHost::new();
    let mut reg = PluginRegistry::new();
    for p in crate::shell_new::first_party_plugins() {
        reg.register(p);
    }
    reg.init_all_with(&host);
    reg.start_all_with(&host);
    let mut pump = Pump::start_with(EventProxy::new(), Duration::from_millis(crate::REDRAW_INTERVAL_MS));
    let (cpu0, start) = (cpu(), Instant::now());
    let (tail, end) = (start + WINDOW - TAIL, start + WINDOW);
    let (first, mut seen) = (WAKES.now(), WAKES.now());
    let observer = crate::observe::shared();
    let walks0 = observer.walks();
    // each pass as (time since start, knocked, the plugins it ticks), before and in the tail
    let (mut settling, mut idle, mut at_tail) = (Vec::new(), Vec::new(), None);
    // a loop is plain after a few thousand passes; no need to run it the whole window
    while settling.len() + idle.len() < 5000 {
        let got = WAKES.wait(seen, if at_tail.is_none() { tail } else { end });
        let now = Instant::now();
        if at_tail.is_none() && now >= tail {
            at_tail = Some((cpu(), observer.walks()));
        }
        if got == seen {
            if now >= end {
                break;
            }
            continue;
        }
        let knocked = got.1 != seen.1;
        seen = got;
        let names = reg.due_at(Instant::now());
        if now < tail { &mut settling } else { &mut idle }.push((now - start, knocked, names));
        reg.tick_all_with(&host);
        pump.settle(Instant::now(), knocked, false, reg.next_due());
    }
    let (cpu1, walks1, took) = (cpu(), observer.walks(), start.elapsed());
    let (cpu_tail, walks_tail) = at_tail.unwrap_or((cpu1, walks1));
    let procs = observer.latest().table.rows().len();
    let settling_walks = walks_tail - walks0;
    let walks_cpu = |walks: u64| WALK_PER_PROC * (walks as u32) * (procs as u32);
    let most_settling_cpu = MOST_SETTLING_OWN_CPU + walks_cpu(most_walks(WINDOW - TAIL));
    let most_tail_cpu = walks_cpu(most_walks(TAIL));
    reg.stop_all_with(&host);
    let (fires, knocks) = (seen.0 - first.0, seen.1 - first.1);
    let (settling_cpu, tail_cpu, tail_walks) = (cpu_tail - cpu0, cpu1 - cpu_tail, walks1 - walks_tail);
    eprintln!(
        "idle pump: {} settling passes, {} idle passes ({fires} clock fires, {knocks} knocks), cpu {settling_cpu:?} settling and {tail_cpu:?} idle, {} walks in settling and {tail_walks} in the tail of {procs} processes, in {took:?}",
        settling.len(),
        idle.len(),
        settling_walks
    );
    eprintln!("idle pump passes: {settling:?} then {idle:?}");
    assert!(settling.len() <= MOST_SETTLING, "settling took more than {MOST_SETTLING} passes");
    assert!(idle.is_empty(), "passes in the last {TAIL:?}");
    assert!(settling_walks <= most_walks(WINDOW - TAIL), "{settling_walks} observer walks settling, more than {}", most_walks(WINDOW - TAIL));
    assert!(tail_walks <= most_walks(TAIL), "{tail_walks} observer walks in the last {TAIL:?}, more than {}", most_walks(TAIL));
    assert!(settling_cpu <= most_settling_cpu, "{settling_cpu:?} cpu settling, more than {most_settling_cpu:?}");
    assert!(tail_cpu <= most_tail_cpu, "{tail_cpu:?} cpu in the last {TAIL:?}, more than {most_tail_cpu:?}");
}
