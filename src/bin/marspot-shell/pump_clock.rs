//! The clock's thread, and when a new plan changes what it does.

use std::sync::atomic::Ordering;
use std::sync::PoisonError;
use std::time::{Duration, Instant};

use marspot::app::EventProxy;

use super::{Plan, Shared};

/// Whether `b` in place of `a` changes nothing the clock does.
pub(super) fn same_effect(a: Plan, b: Plan, now: Instant) -> bool {
    match (a, b) {
        (Plan::At(a), Plan::At(b)) => a == b || (a <= now && b <= now),
        (a, b) => a == b,
    }
}

/// The clock's thread.  Once a planned tick has fired it goes on
/// ticking once a beat until the plan changes, as the clock did before
/// it had plans: a main thread that never settles still gets its passes.
pub(super) fn run(shared: &Shared, wake: &EventProxy, beat: Duration) {
    let mut fired: Option<(u64, Instant)> = None;
    let mut g = shared.plan.lock().unwrap_or_else(PoisonError::into_inner);
    loop {
        let (plan, seen) = *g;
        let target = match plan {
            Plan::Rest => None,
            Plan::At(t) => Some(fired.filter(|(s, _)| *s == seen).map_or(t, |(_, next)| next)),
        };
        let Some(target) = target else {
            g = shared.changed.wait_while(g, |s| s.1 == seen).unwrap_or_else(PoisonError::into_inner);
            continue;
        };
        let now = Instant::now();
        if now < target {
            g = shared
                .changed
                .wait_timeout_while(g, target - now, |s| s.1 == seen)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            continue;
        }
        drop(g);
        shared.ticked.store(true, Ordering::Release);
        wake.wake();
        #[cfg(test)]
        super::idle_tests::WAKES.note(true);
        fired = Some((seen, now + beat));
        g = shared.plan.lock().unwrap_or_else(PoisonError::into_inner);
    }
}
