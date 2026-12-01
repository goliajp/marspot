//! `embed-watch`: the one thread that sleeps in the kqueue.  It wakes
//! for a session process exiting, a control link with something to
//! read, a write in a watched directory or transcript, the session
//! binary being replaced, or this process's own executable moving.
//! With every session idle it waits with no timeout; while one is busy
//! it looks again every 30 s in case a write was missed.

use std::io::Read;
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use crate::inner::{Inner, Job, Table, same};
use crate::helper_types::EndWhy;
use crate::kq::Fired;
use crate::types::{Event, SessionId, State};

const SAFETY_SCAN: Duration = Duration::from_secs(30);
/// Three unplanned exits within this window and a session is not
/// started again until the host opens anew.
const BRAKE_WINDOW: Duration = Duration::from_secs(600);

pub(crate) fn run(inner: Arc<Inner>) {
    let mut fired = Vec::new();
    while !inner.stop.load(Ordering::Acquire) {
        let timeout = next_timeout(&inner);
        if inner.kq.wait(timeout, &mut fired).is_err() {
            return;
        }
        if inner.stop.load(Ordering::Acquire) {
            return;
        }
        // a link only carries frames for a screen nobody draws here, so
        // its traffic alone is no reason to read the transcripts again
        let mut look = fired.is_empty();
        for f in fired.iter().copied() {
            match f {
                Fired::Wake => look = true,
                Fired::Exit(pid) => {
                    exited(&inner, pid);
                    look = true;
                }
                Fired::Readable(fd) => drain(&inner, fd),
                Fired::Vnode(fd) => {
                    moved(&inner, fd);
                    look = true;
                }
            }
        }
        if look {
            refresh(&inner);
            crate::swap::ask_idle(&inner);
        }
    }
}

fn next_timeout(inner: &Inner) -> Option<Duration> {
    let t = inner.table();
    let busy = t.sessions.values().any(|l| l.state == State::Busy);
    let swap = crate::swap::next_due(inner, &t).map(|due| due.saturating_duration_since(Instant::now()));
    match (busy.then_some(SAFETY_SCAN), swap) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// Read what a session's link has to say and drop it: the host draws
/// nothing.  A link that closed is let go.
fn drain(inner: &Inner, fd: RawFd) {
    let mut t = inner.table();
    let Some(live) = t.sessions.values_mut().find(|l| l.control.as_ref().is_some_and(|c| c.as_raw_fd() == fd)) else {
        inner.kq.unwatch_read(fd);
        return;
    };
    let mut buf = [0u8; 16 * 1024];
    let closed = match live.control.as_mut().map(|c| c.read(&mut buf)) {
        Some(Ok(0)) | Some(Err(_)) | None => true,
        Some(Ok(_)) => false,
    };
    if closed {
        inner.kq.unwatch_read(fd);
        live.control = None;
    }
}

fn exited(inner: &Inner, pid: i32) {
    let mut t = inner.table();
    let Some((&id, live)) = t.sessions.iter_mut().find(|(_, l)| l.pid == pid) else { return };
    match live.child.take() {
        Some(mut c) => drop(c.wait()),
        None => drop(crate::l3::reap(pid)),
    }
    live.control = None;
    live.pid = 0;
    if live.meta.helper.is_some() {
        drop(t);
        crate::helpers::finish(inner, id, EndWhy::AgentExited { code: None });
        return;
    }
    if !live.meta.resident {
        let live = t.sessions.remove(&id).expect("found above");
        let _ = std::fs::remove_file(inner.root.record(id));
        inner.accounts.release(live.meta.id);
        inner.emit(Event::SessionState { s: SessionId(id), state: State::Gone, tag: live.tag });
        return;
    }
    let now = Instant::now();
    live.exits.retain(|at| now.duration_since(*at) < BRAKE_WINDOW);
    live.exits.push(now);
    if live.exits.len() >= 3 {
        inner.emit(Event::SessionRestored {
            s: SessionId(id),
            how: crate::types::Restore::Failed("its process exited three times within ten minutes".into()),
        });
        return;
    }
    t.restoring.insert(id);
    drop(t);
    inner.queue(Job::Restore(id));
}

fn moved(inner: &Inner, fd: RawFd) {
    let mut t = inner.table();
    if t.exe_watch.as_ref().is_some_and(|w| w.as_raw_fd() == fd) {
        let _ = crate::root::write_owner(&inner.root);
        t.exe_watch = std::env::current_exe().ok().and_then(|p| inner.kq.watch_path(&p).ok());
        return;
    }
    if t.image_watch.as_ref().is_some_and(|w| w.as_raw_fd() == fd) {
        t.image = image_of(inner);
    }
}

pub(crate) fn image_of(inner: &Inner) -> Option<(u64, u64)> {
    std::fs::metadata(&inner.bin).ok().map(|m| (m.dev(), m.ino()))
}

/// Read every session's state again and report the ones that changed.
pub(crate) fn refresh(inner: &Inner) {
    let mut t = inner.table();
    let Table { sessions, prompts, .. } = &mut *t;
    for (&id, live) in sessions.iter_mut() {
        if live.pid == 0 {
            continue;
        }
        if !live.transcript_watched {
            if let Ok(w) = inner.kq.watch_path(&crate::claude::transcript(&live.meta)) {
                live.watches.push(w);
                live.transcript_watched = true;
            }
        }
        inner.watch_entry(live);
        if let Some(e) = crate::l3::read_entry(&inner.root, id).filter(|e| e.pid == live.pid && e.build != live.build) {
            live.build = e.build.clone();
            inner.emit(Event::SwappedImage { s: SessionId(id), build: e.build });
        }
        let now = crate::claude::state(&live.meta, prompts);
        if !same(&now, &live.state) {
            if now == State::AwaitingInput {
                live.backlog = 0;
            }
            live.state = now;
            inner.state_event(SessionId(id), live);
        }
    }
    crate::helpers::look(inner, &mut t);
}
