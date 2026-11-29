//! The clock the perf gates read: the time the calling thread has spent
//! on a core.  On a shared runner at load1 20 to 400 a piece of work
//! waits for a core longer than it runs, and a gate is about the work,
//! not the queue.  Each gate times work done on its own thread.

use std::time::Duration;

pub struct OnCore(u64);

impl OnCore {
    pub fn now() -> Self {
        Self(thread_cpu_ns())
    }

    pub fn elapsed(&self) -> Duration {
        Duration::from_nanos(thread_cpu_ns() - self.0)
    }
}

#[cfg(target_os = "macos")]
fn thread_cpu_ns() -> u64 {
    // CLOCK_THREAD_CPUTIME_ID in <time.h>
    const THREAD_CPU: u32 = 16;
    unsafe extern "C" {
        fn clock_gettime_nsec_np(clock: u32) -> u64;
    }
    // SAFETY: takes a clock id by value and touches no memory of ours
    unsafe { clock_gettime_nsec_np(THREAD_CPU) }
}

/// Off macOS the gates print their times and hold none, so the wall
/// clock stands in.
#[cfg(not(target_os = "macos"))]
fn thread_cpu_ns() -> u64 {
    static ORIGIN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    ORIGIN.get_or_init(std::time::Instant::now).elapsed().as_nanos() as u64
}
