//! `embed-slow`: what may take seconds, off the watch thread.  Today
//! that is starting a session's process again after it was lost (a
//! machine restart, a crash) and resuming its agent on the same
//! conversation, and ending helpers.  Restores are spaced 4 s apart, as
//! the app spaces its own, so several agents do not start at once.  It
//! also takes up the shared Claude usage readings when no other process
//! keeps them fresh: at open, and then when they are next due, by a
//! timer on the watch thread's kqueue that counts the time the machine
//! sleeps.

use std::sync::Arc;
use std::time::Duration;

use crate::inner::{Inner, Job, Live};
use crate::meta::Meta;
use crate::types::{Event, Restore, SessionId};

const SPACING: Duration = Duration::from_secs(4);

pub(crate) fn run(inner: Arc<Inner>) {
    let mut first = true;
    while let Some(job) = inner.jobs.next() {
        match job {
            Job::Poll => poll(&inner, &mut first),
            job => work(&inner, job, &mut first),
        }
    }
}

/// Every job but `Poll`, also in the waits of a usage pass.  `first`:
/// no restore was done yet.
fn work(inner: &Inner, job: Job, first: &mut bool) {
    match job {
        Job::Restore(id) => {
            if !inner.table().restoring.contains(&id) {
                return;
            }
            if !*first {
                std::thread::sleep(SPACING);
            }
            *first = false;
            restore(inner, id);
        }
        Job::EndHelper(id, why) => _ = crate::helpers::finish(inner, id, why),
        Job::StartQueued => crate::helper_queue::start_queued(inner),
        Job::Poll => {}
    }
}

/// How soon to look again when the readings are due and another
/// process holds the poll lock: it is reading them now.
const HELD_AGAIN: Duration = Duration::from_secs(60);

/// Take up the shared usage readings if they are due, and set when to
/// look next: when they will be due, or a minute on when they still
/// are.  A failure is logged and looked at again a period later.  The
/// other jobs are done while the pass waits for a second look at a
/// login, up to 20 s.
fn poll(inner: &Inner, first: &mut bool) {
    let now = marspot_accounts::unix_now();
    let next = match inner.accounts.poll_usage(now, &mut |d| inner.jobs.work_for(d, &mut |job| work(inner, job, first))) {
        Ok(due) => Duration::from_secs(due.saturating_sub(now).max(0) as u64).max(HELD_AGAIN),
        Err(e) => {
            let _ = crate::root::log_fact(&inner.root, &format!("usage-poll-failed\t{e}"));
            Duration::from_secs((marspot_accounts::usage::STALE_S - marspot_usage_claude::shared::MARGIN_S) as u64)
        }
    };
    if let Err(e) = inner.kq.poll_after(next.as_secs()) {
        let _ = crate::root::log_fact(&inner.root, &format!("usage-poll-timer-failed\t{e}"));
    }
}

fn restore(inner: &Inner, id: u64) {
    let Some(meta) = crate::meta::all(&inner.root).into_iter().find(|m| m.id.0 == id) else {
        inner.table().restoring.remove(&id);
        return;
    };
    if let Err(e) = start_again(inner, meta) {
        inner.table().restoring.remove(&id);
        inner.emit(Event::SessionRestored { s: SessionId(id), how: Restore::Failed(e.to_string()) });
    }
}

/// A new process under the same number, and the agent resumed in its
/// fresh shell, before anyone could have typed into it.  A session
/// ended while this ran is not put back: its new process is hung up.
fn start_again(inner: &Inner, meta: Meta) -> std::io::Result<()> {
    let id = meta.id.0;
    let line = crate::sessions::launch_line(inner, &meta, true, None).map_err(|e| std::io::Error::other(e.to_string()))?;
    let spawned = crate::l3::spawn(&inner.root, &inner.bin, id, &meta.cwd)?;
    // resumed on its conversation, it stays on that account whatever
    // room is left there; a lease format too new to read stops it
    if let Err(e) = inner.accounts.keep(&meta, spawned.entry.pid) {
        crate::l3::hang_up(spawned.entry.pid, Some(spawned.child));
        return Err(std::io::Error::other(e.to_string()));
    }
    crate::l3::wait_drawn(&inner.root, id, Duration::from_secs(5));
    if let Err(e) = crate::l3::type_bytes(&spawned.control, id, line.as_bytes()) {
        crate::l3::hang_up(spawned.entry.pid, Some(spawned.child));
        inner.release(SessionId(id), spawned.entry.pid);
        return Err(e);
    }
    let mut t = inner.table();
    if !t.restoring.remove(&id) {
        drop(t);
        crate::l3::hang_up(spawned.entry.pid, Some(spawned.child));
        crate::l3::forget(&inner.root, id);
        inner.release(SessionId(id), spawned.entry.pid);
        return Ok(());
    }
    let old = t.sessions.remove(&id);
    let mut live = Live::new(meta, spawned.entry.pid, Some(spawned.child), spawned.control, spawned.entry.build);
    if let Some(old) = old {
        live.exits = old.exits;
        live.tag = old.tag;
    }
    live.asked_image = t.image;
    inner.arm(&mut live);
    inner.emit(Event::SessionRestored { s: SessionId(id), how: Restore::Resumed });
    inner.state_event(SessionId(id), &live);
    t.sessions.insert(id, live);
    drop(t);
    inner.kq.wake();
    Ok(())
}
