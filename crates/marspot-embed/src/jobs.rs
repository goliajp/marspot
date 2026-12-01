//! The slow thread's work list.  Nothing in it is dropped: a restore
//! lost would leave a resident session down for good.  It stays
//! bounded because a job is queued at most once per session and kind
//! (a second ask while one waits is the same ask), and sessions are.
//! Besides the list it keeps one deadline, when the usage readings are
//! next due: the thread sleeps until a job comes or that time does.

use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};
use std::time::Instant;

use crate::helper_types::EndWhy;

/// Work for the slow thread.
#[derive(Debug, PartialEq)]
pub(crate) enum Job {
    /// start session `id`'s process again and resume its agent
    Restore(u64),
    /// end helper `id`, reporting why
    EndHelper(u64, EndWhy),
    /// start the helpers waiting for a place
    StartQueued,
    /// take up the shared usage readings if they are due
    Poll,
}

impl Job {
    fn key(&self) -> (u8, u64) {
        match self {
            Job::Restore(id) => (0, *id),
            Job::EndHelper(id, _) => (1, *id),
            Job::StartQueued => (2, 0),
            Job::Poll => (3, 0),
        }
    }
}

#[derive(Default)]
struct List {
    jobs: VecDeque<Job>,
    closed: bool,
    /// when a `Poll` comes due by itself
    poll_at: Option<Instant>,
}

#[derive(Default)]
pub(crate) struct Jobs {
    list: Mutex<List>,
    ready: Condvar,
}

impl Jobs {
    /// Queue `job` unless the same one waits already.
    pub(crate) fn push(&self, job: Job) {
        let mut l = self.list.lock().unwrap_or_else(|e| e.into_inner());
        if l.closed || l.jobs.iter().any(|j| j.key() == job.key()) {
            return;
        }
        l.jobs.push_back(job);
        self.ready.notify_one();
    }

    /// A `Poll` at `at`, in place of any set before.
    pub(crate) fn poll_at(&self, at: Instant) {
        let mut l = self.list.lock().unwrap_or_else(|e| e.into_inner());
        l.poll_at = Some(at);
        self.ready.notify_one();
    }

    /// The next job, waiting for one or for the poll's time; `None`
    /// once closed.
    pub(crate) fn next(&self) -> Option<Job> {
        let mut l = self.list.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if l.closed {
                return None;
            }
            if let Some(j) = l.jobs.pop_front() {
                return Some(j);
            }
            match l.poll_at {
                Some(at) if at <= Instant::now() => {
                    l.poll_at = None;
                    return Some(Job::Poll);
                }
                Some(at) => l = self.ready.wait_timeout(l, at.saturating_duration_since(Instant::now())).unwrap_or_else(|e| e.into_inner()).0,
                None => l = self.ready.wait(l).unwrap_or_else(|e| e.into_inner()),
            }
        }
    }

    pub(crate) fn close(&self) {
        self.list.lock().unwrap_or_else(|e| e.into_inner()).closed = true;
        self.ready.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_job_waiting_already_is_not_queued_twice_and_none_is_dropped() {
        let j = Jobs::default();
        for _ in 0..3 {
            j.push(Job::EndHelper(5, EndWhy::Done));
        }
        for id in 0..200 {
            j.push(Job::Restore(id));
        }
        assert_eq!(j.next(), Some(Job::EndHelper(5, EndWhy::Done)));
        for id in 0..200 {
            assert_eq!(j.next(), Some(Job::Restore(id)), "every restore is kept");
        }
        j.push(Job::EndHelper(5, EndWhy::Stopped));
        assert_eq!(j.next(), Some(Job::EndHelper(5, EndWhy::Stopped)), "queued again once taken");
        j.close();
        assert_eq!(j.next(), None);
    }

    #[test]
    fn a_poll_comes_at_its_time_and_a_job_before_it_does_not_wait() {
        let j = Jobs::default();
        let t = Instant::now();
        let after = std::time::Duration::from_millis(80);
        j.poll_at(t + after);
        j.push(Job::StartQueued);
        assert_eq!(j.next(), Some(Job::StartQueued));
        assert!(t.elapsed() < after, "a queued job is not held for the poll");
        assert_eq!(j.next(), Some(Job::Poll));
        assert!(t.elapsed() >= after, "and the poll waited for its time");
        j.poll_at(Instant::now());
        j.close();
        assert_eq!(j.next(), None, "closed comes before a poll due");
    }
}
