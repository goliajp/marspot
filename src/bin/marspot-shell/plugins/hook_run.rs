//! How the registry runs a plugin's hook: a panic is caught and
//! disables the plugin, and the thread CPU a hook burns is held to
//! `HOOK_BUDGET`.

use std::panic::AssertUnwindSafe;
use std::time::{Duration, Instant};

use marspot::{lx_debug, lx_error, lx_event, lx_warn};

use super::{BUDGET_OVERSHOOT_LIMIT, HOOK_BUDGET, Plugin, PluginError, Slot};

/// Run a Result-returning hook with budget tracking + panic catch.
/// On panic / Err / overshoot: log + (eventually) disable.
pub(super) fn run_hook<F>(slot: &mut Slot, tag: &'static str, f: F)
where
    F: FnOnce(&mut Box<dyn Plugin>) -> Result<(), PluginError>,
{
    let t0 = Instant::now();
    let cpu0 = thread_cpu_now();
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| f(&mut slot.plugin)));
    let dur = t0.elapsed();
    let cpu = thread_cpu_now().saturating_sub(cpu0);
    match result {
        Ok(Ok(())) => {
            check_budget(slot, tag, dur, cpu);
        }
        Ok(Err(e)) => {
            lx_warn!(
                "plugin.hook_err",
                "plugin hook returned error",
                name = slot.metadata.name,
                hook = tag,
                error = format!("{}", e)
            );
            slot.enabled = false;
        }
        Err(_panic) => {
            lx_error!(
                "plugin.panic",
                "plugin panicked — disabling",
                name = slot.metadata.name,
                hook = tag
            );
            slot.enabled = false;
        }
    }
}

/// Same as `run_hook_void` but for value-returning hooks
/// (pane_badge_menu).  A panic disables the plugin and yields `None`.
pub(super) fn run_hook_ret<T, F>(slot: &mut Slot, tag: &'static str, f: F) -> Option<T>
where
    F: FnOnce(&mut Box<dyn Plugin>) -> T,
{
    let t0 = Instant::now();
    let cpu0 = thread_cpu_now();
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| f(&mut slot.plugin)));
    let dur = t0.elapsed();
    let cpu = thread_cpu_now().saturating_sub(cpu0);
    match result {
        Ok(v) => {
            check_budget(slot, tag, dur, cpu);
            Some(v)
        }
        Err(_panic) => {
            lx_error!(
                "plugin.panic",
                "plugin panicked — disabling",
                name = slot.metadata.name,
                hook = tag
            );
            slot.enabled = false;
            None
        }
    }
}

/// Same as `run_hook` but for `()`-returning hooks (tick/stop).
pub(super) fn run_hook_void<F>(slot: &mut Slot, tag: &'static str, f: F)
where
    F: FnOnce(&mut Box<dyn Plugin>),
{
    let t0 = Instant::now();
    let cpu0 = thread_cpu_now();
    let result = std::panic::catch_unwind(AssertUnwindSafe(|| f(&mut slot.plugin)));
    let dur = t0.elapsed();
    let cpu = thread_cpu_now().saturating_sub(cpu0);
    match result {
        Ok(()) => {
            check_budget(slot, tag, dur, cpu);
        }
        Err(_panic) => {
            lx_error!(
                "plugin.panic",
                "plugin panicked — disabling",
                name = slot.metadata.name,
                hook = tag
            );
            slot.enabled = false;
        }
    }
}

/// CPU this thread has actually burned, as opposed to wall-clock.
///
/// The budget exists to catch a hook that hogs the thread the window
/// is drawn on. Wall-clock cannot tell that from a hook that was
/// descheduled while something else had the machine -- and on a busy
/// host it reads the second as the first. Two consecutive "slow"
/// ticks were recorded on 2026-09-30 at 17:26:00 and 17:26:02, both
/// around 70 ms, with nothing logged between them and a build running
/// on the same machine. One more and the plugin that reclaims panes
/// and switches accounts would have disabled itself over somebody
/// else's load.
///
/// So the strike is decided on CPU time and the log still reports the
/// wall-clock, because the wall-clock is what the user felt.
pub(super) fn thread_cpu_now() -> Duration {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `ts` is a valid, correctly-aligned timespec we own, and
    // the clock id is a constant this platform defines.
    let ok = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) } == 0;
    if ok {
        Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
    } else {
        // No clock: fall back to charging nothing, which cannot
        // disable a plugin. A missing clock is not a plugin's fault.
        Duration::ZERO
    }
}

pub(super) fn check_budget(slot: &mut Slot, tag: &'static str, dur: Duration, cpu: Duration) {
    if cpu > HOOK_BUDGET {
        slot.consecutive_overshoots += 1;
        lx_warn!(
            "plugin.budget_overshoot",
            "plugin hook exceeded budget",
            name = slot.metadata.name,
            hook = tag,
            dur_us = dur.as_micros() as u64,
            cpu_us = cpu.as_micros() as u64,
            budget_us = HOOK_BUDGET.as_micros() as u64,
            count = slot.consecutive_overshoots
        );
        if slot.consecutive_overshoots >= BUDGET_OVERSHOOT_LIMIT {
            lx_event!(
                "plugin.disabled",
                "plugin auto-disabled — budget overshoot limit reached",
                name = slot.metadata.name,
                limit = BUDGET_OVERSHOOT_LIMIT
            );
            slot.enabled = false;
        }
    } else {
        // Clean run resets the counter — we only care about runaway
        // sustained overshoots, not the occasional GC pause.
        slot.consecutive_overshoots = 0;
        lx_debug!(
            "plugin.hook_dur",
            "plugin hook finished",
            name = slot.metadata.name,
            hook = tag,
            dur_us = dur.as_micros() as u64,
            cpu_us = cpu.as_micros() as u64
        );
    }
}
