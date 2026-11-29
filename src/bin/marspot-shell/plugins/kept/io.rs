//! The keeper's file work and its opens, on one thread of its own: the
//! main thread's tick only asks and reads what was last found.  Reading
//! `kept-panes.tsv`, writing `touched.tsv`, opening a gone pane (it
//! waits for the core) and binding the new pane to its row (it takes
//! the file's lock, which may wait) all run here.  A job whose outcome
//! the main thread has to act on knocks for a pass.
//!
//! A bind that cannot be written is kept as pending and tried again,
//! 2 s at first and doubling to a minute, for as long as the new pane is
//! open; while it is pending the keeper takes the row to be that pane,
//! so the row is not opened a second time.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use marspot_term::kept_panes::{self, Kept};
use marspot_term::{lx_info, lx_warn};

use super::{Ident, ident};
use crate::plugins::cold_restore as cold;

const BIND_RETRY: Duration = Duration::from_secs(2);
const BIND_RETRY_MAX: Duration = Duration::from_secs(60);

/// How a gone pane is opened: the directory and name to its session id.
pub(crate) type Opener = Arc<dyn Fn(&str, Option<&str>) -> Result<u64, String> + Send + Sync>;

pub(crate) fn real_opener() -> Opener {
    Arc::new(|cwd, name| crate::pane_control::ops_keep::open_kept(cwd, name).map_err(|e| e.message))
}

/// An open the main thread asked for.
struct Open {
    id: Ident,
    cwd: String,
    name: Option<String>,
    opener: Opener,
}

#[derive(Default)]
struct Todo {
    reread: bool,
    /// Knock once the read is done even when nothing changed.
    fresh: bool,
    touched: Option<(PathBuf, String)>,
    open: Option<Open>,
    /// An open asked for and not yet come to anything.
    opening: bool,
    busy: bool,
    quit: bool,
}

/// What the thread found, for the main thread.
#[derive(Default)]
pub(crate) struct Found {
    pub(crate) rows: Vec<Kept>,
    /// When the rows were last read; None before the first read.
    pub(crate) read_at: Option<Instant>,
    /// Opens that came to something since the main thread last looked.
    pub(crate) opened: Vec<(Ident, Result<u64, String>)>,
    /// Rows whose pane was opened again and whose bind is not written.
    pub(crate) pending: HashMap<Ident, u64>,
}

struct Shared {
    todo: Mutex<Todo>,
    cv: Condvar,
    found: Mutex<Found>,
    news: AtomicBool,
}

pub(crate) struct Io {
    s: Arc<Shared>,
}

/// A bind still to write: the new session, when to try next, the wait after that.
type Retry = (u64, Instant, Duration);

impl Io {
    pub(crate) fn start() -> std::io::Result<Self> {
        let s = Arc::new(Shared { todo: Mutex::default(), cv: Condvar::new(), found: Mutex::default(), news: AtomicBool::new(false) });
        let worker = Arc::clone(&s);
        std::thread::Builder::new().name("kept-io".into()).spawn(move || run(&worker))?;
        Ok(Self { s })
    }

    fn ask(&self, f: impl FnOnce(&mut Todo)) {
        f(&mut self.s.todo.lock().unwrap());
        self.s.cv.notify_one();
    }

    /// Read the rows again if the file changed; `fresh`: knock when
    /// done even if it did not.
    pub(crate) fn reread(&self, fresh: bool) {
        self.ask(|t| {
            t.reread = true;
            t.fresh |= fresh;
        });
    }

    pub(crate) fn write_touched(&self, path: PathBuf, text: String) {
        self.ask(|t| t.touched = Some((path, text)));
    }

    /// Open `k` again for the row `id`; false while another open is under way.
    pub(crate) fn open(&self, id: Ident, k: &Kept, opener: Opener) -> bool {
        let mut t = self.s.todo.lock().unwrap();
        if t.opening {
            return false;
        }
        t.opening = true;
        t.open = Some(Open { id, cwd: k.cwd.clone(), name: k.name.clone(), opener });
        drop(t);
        self.s.cv.notify_one();
        true
    }

    /// Whether a job that came to something is waiting for a pass.
    pub(crate) fn news(&self) -> bool {
        self.s.news.load(Ordering::Acquire)
    }

    pub(crate) fn take_news(&self) {
        self.s.news.store(false, Ordering::Release);
    }

    /// What was found: the rows, when they were read and the pending
    /// binds as they are now, and the opens done since the last call.
    pub(crate) fn found(&self) -> Found {
        let mut f = self.s.found.lock().unwrap();
        Found { rows: f.rows.clone(), read_at: f.read_at, opened: std::mem::take(&mut f.opened), pending: f.pending.clone() }
    }

    /// Wait until everything asked for is done.
    #[cfg(test)]
    pub(crate) fn settle(&self) {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            {
                let t = self.s.todo.lock().unwrap();
                if !t.reread && t.touched.is_none() && t.open.is_none() && !t.busy {
                    return;
                }
            }
            assert!(Instant::now() < deadline, "the keeper's thread did not settle");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for Io {
    fn drop(&mut self) {
        self.ask(|t| t.quit = true);
    }
}

/// The next job, or None to quit; waits for one or for the first retry due.
fn next_job(s: &Shared, retries: &HashMap<Ident, Retry>) -> Option<(bool, bool, Option<(PathBuf, String)>, Option<Open>)> {
    let mut t = s.todo.lock().unwrap();
    loop {
        if t.quit {
            return None;
        }
        let due = retries.values().map(|r| r.1).min();
        let now = Instant::now();
        if t.reread || t.touched.is_some() || t.open.is_some() || due.is_some_and(|d| d <= now) {
            break;
        }
        t = match due {
            Some(d) => s.cv.wait_timeout(t, d - now).unwrap().0,
            None => s.cv.wait(t).unwrap(),
        };
    }
    t.busy = true;
    Some((std::mem::take(&mut t.reread), std::mem::take(&mut t.fresh), t.touched.take(), t.open.take()))
}

fn run(s: &Shared) {
    let mut sig = None;
    let mut retries: HashMap<Ident, Retry> = HashMap::new();
    while let Some((reread, fresh, touched, open)) = next_job(s, &retries) {
        let mut news = fresh;
        if let Some((path, text)) = touched
            && let Err(e) = super::state::write_touched(&path, &text)
        {
            lx_warn!("kept.touched_not_written", &format!("{}: {e}", path.display()));
        }
        let mut wrote = false;
        if let Some(o) = open {
            let out = (o.opener)(&o.cwd, o.name.as_deref());
            if let Ok(sid) = out {
                wrote |= bind_now(&mut retries, o.id.clone(), sid, true);
            }
            s.found.lock().unwrap().opened.push((o.id, out));
            s.todo.lock().unwrap().opening = false;
            news = true;
        }
        let (w, dropped) = retry_due(&mut retries);
        wrote |= w;
        news |= dropped;
        if reread || wrote {
            let now_sig = sig_of();
            if now_sig != sig || now_sig.is_none() || wrote {
                sig = now_sig;
                let rows = kept_panes::read();
                let mut f = s.found.lock().unwrap();
                news |= f.rows != rows;
                f.rows = rows;
            }
            s.found.lock().unwrap().read_at = Some(Instant::now());
        }
        let pending: HashMap<Ident, u64> = retries.iter().map(|(id, r)| (id.clone(), r.0)).collect();
        {
            let mut f = s.found.lock().unwrap();
            news |= f.pending != pending;
            f.pending = pending;
        }
        s.todo.lock().unwrap().busy = false;
        if news {
            s.news.store(true, Ordering::Release);
            crate::pump::knock();
        }
    }
}

/// Try again every bind that is due; whether the file was written, and
/// whether a bind was dropped because its pane went.
fn retry_due(retries: &mut HashMap<Ident, Retry>) -> (bool, bool) {
    let now = Instant::now();
    let due: Vec<(Ident, u64)> = retries.iter().filter(|(_, r)| r.1 <= now).map(|(id, r)| (id.clone(), r.0)).collect();
    let (mut wrote, mut dropped) = (false, false);
    for (id, sid) in due {
        if cold::pane_open(sid) {
            wrote |= bind_now(retries, id, sid, false);
        } else {
            retries.remove(&id);
            lx_info!("kept.bind_dropped", &format!("pane {sid} for {id:?} is gone before its bind was written"));
            dropped = true;
        }
    }
    (wrote, dropped)
}

/// Write pane `sid` into the row `id`; on failure it is kept in
/// `retries` for the next try.  Whether the file was written.
fn bind_now(retries: &mut HashMap<Ident, Retry>, id: Ident, sid: u64, first: bool) -> bool {
    match bind(&id, sid) {
        Ok(found) => {
            retries.remove(&id);
            lx_info!("kept.bound", &format!("pane {sid} bound to {id:?} (row there: {found})"));
            found
        }
        Err(e) => {
            let wait = if first { BIND_RETRY } else { retries.get(&id).map_or(BIND_RETRY, |r| (r.2 * 2).min(BIND_RETRY_MAX)) };
            lx_warn!("kept.bind_failed", &format!("pane {sid} for {id:?}: {e}; tried again in {}s", wait.as_secs()));
            retries.insert(id, (sid, Instant::now() + wait, wait));
            false
        }
    }
}

/// Bind pane `sid` to the row `id`; false when the row is gone.
pub(crate) fn bind(id: &Ident, sid: u64) -> std::io::Result<bool> {
    kept_panes::update(|rows| {
        let at = rows.iter().position(|r| ident(r) == *id);
        Ok(match at {
            Some(i) => {
                rows[i].sid = Some(sid);
                (true, true)
            }
            None => (false, false),
        })
    })
}

type Sig = (SystemTime, u64, u64);

fn sig_of() -> Option<Sig> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(marspot_term::paths::state_root().join("kept-panes.tsv")).ok()?;
    Some((m.modified().ok()?, m.len(), m.ino()))
}
