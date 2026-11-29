//! The keeper's file work and its opens, on one thread of its own: the
//! main thread's tick only asks and reads what was last found.  Loading
//! `touched.tsv`, reading `kept-panes.tsv`, looking at which kept panes
//! are still open (each a look in the session directory), writing
//! `touched.tsv`, opening a gone pane (it waits for the core) and
//! binding the new pane to its row (`bind`) all run here.  A job whose
//! outcome the main thread has to act on knocks for a pass.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Instant, SystemTime};

use marspot_term::kept_panes::{self, Kept};
use marspot_term::lx_warn;

use super::bind::Binds;
use super::state::Touched;
use super::Ident;
use crate::plugins::cold_restore as cold;

/// How a gone pane is opened: the directory and name to its session id.
pub(crate) type Opener = Arc<dyn Fn(&str, Option<&str>) -> Result<u64, String> + Send + Sync>;

pub(crate) fn real_opener() -> Opener {
    Arc::new(|cwd, name| crate::pane_control::ops_keep::open_kept(cwd, name).map_err(|e| e.message))
}

/// An open the main thread asked for.
struct Open {
    id: Ident,
    row: Kept,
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
    /// Of the rows' sessions and the pending binds' panes, the ones
    /// still open (`cold_restore::pane_open`) as of that read.
    pub(crate) open: HashSet<u64>,
    /// Opens that came to something since the main thread last looked.
    pub(crate) opened: Vec<(Ident, Result<u64, String>)>,
    /// Rows whose pane was opened again and whose bind is not written.
    pub(crate) pending: HashMap<Ident, u64>,
    /// The shells typed into as the last shell process left them, once.
    pub(crate) touched: Option<Touched>,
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

impl Io {
    /// Start the thread; `dir` is the keeper's state directory.
    pub(crate) fn start(dir: PathBuf) -> std::io::Result<Self> {
        let s = Arc::new(Shared { todo: Mutex::default(), cv: Condvar::new(), found: Mutex::default(), news: AtomicBool::new(false) });
        let worker = Arc::clone(&s);
        // busy until the first files are loaded, so a settle waits for them
        s.todo.lock().unwrap().busy = true;
        std::thread::Builder::new().name("kept-io".into()).spawn(move || run(&worker, dir))?;
        Ok(Self { s })
    }

    fn ask(&self, f: impl FnOnce(&mut Todo)) {
        f(&mut self.s.todo.lock().unwrap());
        self.s.cv.notify_one();
    }

    /// Read the rows again if the file changed, and look again at which
    /// panes are open; `fresh`: knock when done even if nothing changed.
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
        t.open = Some(Open { id, row: k.clone(), opener });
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

    /// What was found: the rows, when they were read, which panes are
    /// open and the pending binds as they are now; the opens done and
    /// the shells typed into since the last call.
    pub(crate) fn found(&self) -> Found {
        let mut f = self.s.found.lock().unwrap();
        Found {
            rows: f.rows.clone(),
            read_at: f.read_at,
            open: f.open.clone(),
            opened: std::mem::take(&mut f.opened),
            pending: f.pending.clone(),
            touched: f.touched.take(),
        }
    }

    /// Wait until everything asked for is done.
    #[cfg(test)]
    pub(crate) fn settle(&self) {
        let deadline = Instant::now() + std::time::Duration::from_secs(20);
        loop {
            {
                let t = self.s.todo.lock().unwrap();
                if !t.reread && t.touched.is_none() && t.open.is_none() && !t.busy {
                    return;
                }
            }
            assert!(Instant::now() < deadline, "the keeper's thread did not settle");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
}

impl Drop for Io {
    fn drop(&mut self) {
        self.ask(|t| t.quit = true);
    }
}

/// One job: knock regardless, the touched file to write, the open.  Every
/// job reads the rows again if they changed.
type Job = (bool, Option<(PathBuf, String)>, Option<Open>);

/// The next job, or None to quit; waits for one or for the first retry due.
fn next_job(s: &Shared, binds: &Binds) -> Option<Job> {
    let mut t = s.todo.lock().unwrap();
    t.busy = false;
    loop {
        if t.quit {
            return None;
        }
        let due = binds.due();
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
    t.reread = false;
    Some((std::mem::take(&mut t.fresh), t.touched.take(), t.open.take()))
}

fn run(s: &Shared, dir: PathBuf) {
    s.found.lock().unwrap().touched = Some(Touched::load(dir));
    let mut binds = Binds::load();
    let (mut rows, mut sig) = (Vec::new(), None);
    // the first read happens with the first job: init asks for it
    while let Some((fresh, touched, open)) = next_job(s, &binds) {
        let mut news = fresh;
        if let Some((path, text)) = touched
            && let Err(e) = super::state::write_touched(&path, &text)
        {
            lx_warn!("kept.touched_not_written", &format!("{}: {e}", path.display()));
        }
        let mut wrote = false;
        if let Some(o) = open {
            let out = (o.opener)(&o.row.cwd, o.row.name.as_deref());
            if let Ok(sid) = out {
                wrote |= binds.bind_now(o.row, sid);
            }
            s.found.lock().unwrap().opened.push((o.id, out));
            s.todo.lock().unwrap().opening = false;
            news = true;
        }
        let (w, dropped) = binds.retry_due();
        wrote |= w;
        news |= dropped;
        news |= read(s, &mut rows, &mut sig, wrote, &mut binds);
        binds.write();
        let pending = binds.pending();
        let mut f = s.found.lock().unwrap();
        news |= f.pending != pending;
        f.pending = pending;
        drop(f);
        if news {
            s.news.store(true, Ordering::Release);
            crate::pump::knock();
        }
    }
}

/// Read the rows when the file changed (or `force`), and which of their
/// panes and the pending binds' panes are open; whether any of it
/// changed.  `rows`: as last read.
fn read(s: &Shared, rows: &mut Vec<Kept>, sig: &mut Option<Sig>, force: bool, binds: &mut Binds) -> bool {
    let now_sig = sig_of();
    if now_sig != *sig || now_sig.is_none() || force {
        *sig = now_sig;
        *rows = kept_panes::read();
    }
    let mut news = binds.keep_rows(rows);
    let sids = rows.iter().filter_map(|k| k.sid).chain(binds.retries.values().map(|r| r.sid));
    let open: HashSet<u64> = sids.filter(|s| cold::pane_open(*s)).collect();
    let mut f = s.found.lock().unwrap();
    news |= f.rows != *rows || f.open != open;
    f.rows.clone_from(rows);
    f.open = open;
    f.read_at = Some(Instant::now());
    news
}

type Sig = (SystemTime, u64, u64);

fn sig_of() -> Option<Sig> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(marspot_term::paths::state_root().join("kept-panes.tsv")).ok()?;
    Some((m.modified().ok()?, m.len(), m.ino()))
}
