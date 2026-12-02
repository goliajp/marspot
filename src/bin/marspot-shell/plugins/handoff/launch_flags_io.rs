//! Reading and writing `pane-flags.tsv`, never on the main thread: the
//! plugins' ticks and the control socket's requests run there, and a
//! read of a flag's file on a network volume has taken six seconds.

use std::collections::{HashMap, VecDeque};
use std::sync::{Mutex, MutexGuard};

use super::{Agent, ROWS_CAP, Table, decode, encode, file, table};

/// Changes made before the table was loaded wait at most this many.
const PENDING_CAP: usize = 1024;

/// A change to the table; the pane to keep when it changed a row.
pub(crate) type Change = Box<dyn FnOnce(&mut Table) -> Option<u64> + Send>;

/// The changes waiting for the table to load, applied in the order they
/// came by one loader at a time.
pub(crate) struct Pending {
    pub(crate) loading: bool,
    changes: VecDeque<Change>,
}

static PENDING: Mutex<Pending> = Mutex::new(Pending { loading: false, changes: VecDeque::new() });

pub(crate) fn pending() -> MutexGuard<'static, Pending> {
    PENDING.lock().unwrap_or_else(|p| p.into_inner())
}

/// Put `f` after the changes waiting, and start the loader if none runs.
pub(crate) fn queue(mut p: MutexGuard<'static, Pending>, f: Change) {
    if p.changes.len() >= PENDING_CAP {
        p.changes.pop_front();
        marspot::lx_warn!("launch_flags.pending_full", &format!("{PENDING_CAP} changes wait for pane-flags.tsv to load; the oldest is dropped"));
    }
    p.changes.push_back(f);
    if std::mem::replace(&mut p.loading, true) {
        return;
    }
    drop(p);
    if !on_main() {
        drain();
    } else if !spawn(drain) {
        let mut p = pending();
        p.loading = false;
        p.changes.clear();
    }
}

/// Load the table, then apply the waiting changes one by one.  May block.
fn drain() {
    loaded(|_| ());
    loop {
        let f = {
            let mut p = pending();
            match p.changes.pop_front() {
                Some(f) => f,
                None => {
                    p.loading = false;
                    return;
                }
            }
        };
        if let Some(keep) = loaded(f) {
            persist(keep);
        }
    }
}

#[cfg(test)]
thread_local! {
    /// A test thread that stands for the main thread.
    pub(crate) static AS_MAIN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether this is the main thread, where nothing may wait on a disk.
pub(crate) fn on_main() -> bool {
    #[cfg(test)]
    if AS_MAIN.with(std::cell::Cell::get) {
        return true;
    }
    objc2::MainThreadMarker::new().is_some()
}

/// Run `f` here, or on a thread of its own when this is the main thread.
pub(crate) fn off_main(f: impl FnOnce() + Send + 'static) {
    if on_main() {
        spawn(f);
    } else {
        f();
    }
}

/// Whether the thread started.
pub(crate) fn spawn(f: impl FnOnce() + Send + 'static) -> bool {
    match marspot_term::threads::Builder::new().name("l1-launch-flags".into()).spawn(f) {
        Ok(_) => true,
        Err(e) => {
            marspot::lx_warn!("launch_flags.no_thread", &e.to_string());
            false
        }
    }
}

/// `f` on the table, read from its file first when it is not loaded.
/// May block: never on the main thread.
pub(crate) fn loaded<T>(f: impl FnOnce(&mut Table) -> T) -> T {
    let path = file();
    {
        let mut t = table();
        if let Some(t) = t.as_mut().filter(|t| t.path == path) {
            return f(t);
        }
    }
    let rows = decode(&std::fs::read_to_string(&path).unwrap_or_default());
    let mut t = table();
    if t.as_ref().is_none_or(|t| t.path != path) {
        *t = Some(Table { path, rows, started: HashMap::new() });
    }
    f(t.as_mut().expect("loaded above"))
}

/// The flags pane `sid` keeps for `agent`.  May block.
pub(crate) fn of(sid: u64, agent: Agent) -> Vec<String> {
    loaded(|t| t.rows.iter().find(|r| r.sid == sid && r.agent == agent).map(|r| r.words.clone()).unwrap_or_default())
}

/// One write at a time, each of the table as it is then, so a later
/// state is never overwritten by an earlier one.
static WRITE: Mutex<()> = Mutex::new(());

/// Write the rows, those of panes that are gone dropped first; `keep`:
/// a pane whose session directory may not be there yet.  May block.
pub(crate) fn persist(keep: u64) {
    let _one = WRITE.lock().unwrap_or_else(|p| p.into_inner());
    let mut live = marspot_term::session_registry::list_session_dir_ids();
    // a kept pane that is gone is opened again with its flags
    live.extend(marspot_term::kept_panes::read().into_iter().filter_map(|k| k.sid));
    let (path, text) = {
        let mut t = table();
        let Some(t) = t.as_mut() else { return };
        t.rows.retain(|r| r.sid == keep || live.contains(&r.sid));
        let over = t.rows.len().saturating_sub(ROWS_CAP);
        t.rows.drain(..over);
        (t.path.clone(), encode(&t.rows))
    };
    let Some(dir) = path.parent() else { return };
    let tmp = path.with_extension("tmp");
    let written = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&tmp, text)).and_then(|()| std::fs::rename(&tmp, &path));
    if let Err(e) = written {
        marspot::lx_warn!("launch_flags.not_written", &format!("{}: {e}", path.display()));
    }
}
