//! Jobs spread over threads with at most one running per core in the
//! whole test process, however many tests fan out at once.
//!
//! Every job still gets a fresh thread of its own, so thread-local state
//! (`READ_SALT`, the diagnostics' logs) starts as it would in a thread
//! spawned for that job alone, and the results come back in input order:
//! the output never depends on how the jobs were scheduled.  A fan-out
//! from inside a job takes no slots and runs its jobs one after another,
//! each on its own thread, so nested fan-outs never multiply the bound
//! and never wait on slots their callers hold.

use std::cell::Cell;
use std::sync::{Condvar, Mutex};

static FREE: Mutex<Option<usize>> = Mutex::new(None);
static FREED: Condvar = Condvar::new();

thread_local! {
    static IN_JOB: Cell<bool> = const { Cell::new(false) };
}

struct Slot;

impl Slot {
    fn take() -> Slot {
        let mut free = FREE.lock().expect("no thread panics holding the slots");
        free.get_or_insert_with(|| std::thread::available_parallelism().expect("the core count reads").get());
        while *free == Some(0) {
            free = FREED.wait(free).expect("no thread panics holding the slots");
        }
        *free.as_mut().expect("set above") -= 1;
        Slot
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        *FREE.lock().expect("no thread panics holding the slots").as_mut().expect("set when taken") += 1;
        FREED.notify_one();
    }
}

pub(in crate::sched::level2) type Job<'a, R> = Box<dyn FnOnce() -> R + Send + 'a>;

/// Each job on its own thread, at most one per core running at a time;
/// the results in the jobs' order.
pub(in crate::sched::level2) fn jobs<'a, R: Send + 'a>(jobs: Vec<Job<'a, R>>) -> Vec<R> {
    let nested = IN_JOB.get();
    std::thread::scope(|s| {
        let start = |job: Job<'a, R>| {
            let slot = (!nested).then(Slot::take);
            s.spawn(move || {
                IN_JOB.set(true);
                let r = job();
                drop(slot);
                r
            })
        };
        if nested {
            return jobs.into_iter().map(|job| start(job).join().expect("a job ran")).collect();
        }
        let started: Vec<_> = jobs.into_iter().map(start).collect();
        started.into_iter().map(|h| h.join().expect("a job ran")).collect()
    })
}

/// `f` of each item, as `jobs`.
pub(in crate::sched::level2) fn map<T: Send, R: Send>(items: impl IntoIterator<Item = T>, f: impl Fn(T) -> R + Sync) -> Vec<R> {
    let f = &f;
    jobs(items.into_iter().map(|x| Box::new(move || f(x)) as Job<'_, R>).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn sched_fan_keeps_order_and_never_runs_more_than_a_core_each() {
        let cores = std::thread::available_parallelism().expect("the core count reads").get();
        let (now, peak) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let out = map(0..4 * cores, |k| {
            let n = now.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(n, Ordering::SeqCst);
            let inner = map(0..3, |j| (k, j, IN_JOB.get()));
            std::thread::sleep(std::time::Duration::from_millis(5));
            now.fetch_sub(1, Ordering::SeqCst);
            inner
        });
        assert_eq!(out, (0..4 * cores).map(|k| (0..3).map(|j| (k, j, true)).collect::<Vec<_>>()).collect::<Vec<_>>());
        assert!(peak.load(Ordering::SeqCst) <= cores, "{} jobs ran at once on {cores} cores", peak.load(Ordering::SeqCst));
    }
}
