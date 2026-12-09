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

use crate::inner::{Inner, Job, Live, Table, same};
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
        inner.wakeups.fetch_add(1, Ordering::Relaxed);
        if inner.stop.load(Ordering::Acquire) {
            return;
        }
        // a link only carries frames for a screen nobody draws here, so
        // its traffic alone is no reason to read the transcripts again
        let mut look = fired.is_empty();
        for f in fired.iter().copied() {
            match f {
                Fired::Wake => look = true,
                Fired::Poll => inner.jobs.push(crate::inner::Job::Poll),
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
    let busy = scan_wanted(t.sessions.values());
    let swap = crate::swap::next_due(inner, &t).map(|due| due.saturating_duration_since(Instant::now()));
    let now = std::time::SystemTime::now();
    let budget = t
        .sessions
        .values()
        // one whose end is queued is the slow thread's now: a passed
        // deadline would otherwise make every wait return at once
        .filter(|l| l.pid != 0 && !l.ending)
        .filter_map(|l| crate::helpers::deadline(&l.meta))
        .map(|d| d.duration_since(now).unwrap_or_default())
        .min();
    let limit = crate::said::unread_limit(inner);
    let unread = t
        .sessions
        .values()
        .filter(|l| l.pid != 0 && !l.ending)
        .filter_map(|l| crate::said::unread_due(l, limit))
        .map(|d| d.saturating_duration_since(Instant::now()))
        .min();
    [busy.then_some(SAFETY_SCAN), swap, budget, unread].into_iter().flatten().min()
}

/// Whether a session's agent is at work, so a missed write would leave
/// its state stale: one whose process is being started again is not,
/// whatever its state last read.
fn scan_wanted<'a>(mut lives: impl Iterator<Item = &'a Live>) -> bool {
    lives.any(|l| l.pid != 0 && l.state == State::Busy)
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
        Some(c) => crate::l3::wait_child(c),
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
        crate::l3::forget(&inner.root, id);
        inner.release(live.meta.id, pid);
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
    let said = crate::said::read(inner);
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
        if !live.dir_watches.is_empty() && live.transcript_watched && crate::claude::settled(&live.meta) {
            live.dir_watches.clear();
        }
        inner.watch_entry(live);
        if let Some(e) = crate::l3::read_entry(&inner.root, id).filter(|e| e.pid == live.pid && e.build != live.build) {
            live.build = e.build.clone();
            inner.emit(Event::SwappedImage { s: SessionId(id), build: e.build });
        }
        let (now, up) = crate::claude::state(&live.meta, prompts);
        // a helper's agent coming up moves it from `Starting` while its
        // state may still read `Busy`
        let came_up = up && !live.agent_up && live.meta.helper.is_some();
        live.agent_up |= up;
        if !same(&now, &live.state) || came_up {
            if now == State::AwaitingInput {
                live.backlog = 0;
            }
            live.state = now;
            inner.state_event(SessionId(id), live);
        }
    }
    crate::helpers::look(inner, &mut t, said);
    let routed = crate::names::routed(&t);
    drop(t);
    crate::divert::sync(inner, &routed);
    crate::names::publish(inner, &mut inner.table());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta::Meta;
    use crate::types::{Agent, Class, SessionName};

    fn live(pid: i32, state: State) -> Live {
        let meta = Meta {
            id: SessionId(1),
            name: SessionName::new("w1").unwrap(),
            agent: Agent::Claude,
            model: None,
            profile: None,
            named_account: false,
            config_dir: "/tmp/c".into(),
            cwd: "/tmp".into(),
            args: Vec::new(),
            class: Class::Prompting,
            resident: true,
            conversation: "u".into(),
            started_at: std::time::UNIX_EPOCH,
            helper: None,
            reach: Default::default(),
        };
        let mut l = Live::new(meta, pid, None, std::os::unix::net::UnixStream::pair().unwrap().0, String::new());
        l.state = state;
        l
    }

    /// A helper past its budget whose end waits on a slow thread that
    /// is busy elsewhere (here: none runs) must not make the watch
    /// thread's wait return at once, again and again.
    #[test]
    fn a_passed_budget_costs_the_watch_thread_a_bounded_number_of_wakeups() {
        let dir = std::env::temp_dir().join(format!("embed-watch-{}-{}", std::process::id(), marspot_peer::rand::hex(4)));
        let inner = Arc::new(Inner::for_test(&dir));
        let mut child = std::process::Command::new("/bin/sleep").arg("30").spawn().unwrap();
        let mut l = live(child.id() as i32, State::Busy);
        l.meta.config_dir = dir.join("config");
        l.meta.resident = false;
        l.meta.started_at = std::time::SystemTime::now() - Duration::from_secs(10);
        l.meta.helper = Some(crate::meta::HelperMeta {
            parent: crate::helper_types::Parent::Host,
            tag: None,
            budget: Some(Duration::from_secs(1)),
        });
        {
            let mut t = inner.table();
            // nothing to publish: no table is written to a real registry
            t.names = Some(Vec::new());
            t.sessions.insert(1, l);
        }
        let w = Arc::clone(&inner);
        let thread = std::thread::spawn(move || run(w));
        std::thread::sleep(Duration::from_secs(2));
        inner.stop.store(true, Ordering::Release);
        inner.kq.wake();
        thread.join().unwrap();
        let wakeups = inner.wakeups.load(Ordering::Relaxed);
        assert_eq!(inner.jobs.next(), Some(Job::EndHelper(1, EndWhy::Budget)), "its end was queued");
        assert!(wakeups <= 3, "the watch thread spun on a passed deadline: {wakeups} wakeups in 2 s");
        let _ = child.kill();
        let _ = child.wait();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_a_busy_session_with_a_process_keeps_the_safety_scan() {
        assert!(!scan_wanted([live(0, State::Busy), live(7, State::AwaitingInput)].iter()));
        assert!(scan_wanted([live(0, State::Busy), live(7, State::Busy)].iter()));
    }
}
