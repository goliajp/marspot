//! `embed-slow`: what may take seconds, off the watch thread.  Today
//! that is starting a session's process again after it was lost (a
//! machine restart, a crash) and resuming its agent on the same
//! conversation, and ending helpers.  Restores are spaced 4 s apart, as
//! the app spaces its own, so several agents do not start at once.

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
            Job::Restore(id) => {
                if !inner.table().restoring.contains(&id) {
                    continue;
                }
                if !first {
                    std::thread::sleep(SPACING);
                }
                first = false;
                restore(&inner, id);
            }
            Job::EndHelper(id, why) => {
                crate::helpers::finish(&inner, id, why);
            }
            Job::StartQueued => crate::helper_queue::start_queued(&inner),
        }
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
