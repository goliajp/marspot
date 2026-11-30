//! Binding a pane opened again to its row, on the keeper's thread.  A
//! bind that cannot be written is kept as pending and tried again, 2 s
//! at first and doubling to a minute, for as long as the new pane is
//! open and its row is there.  The pending binds are listed in
//! `kept-panes-pending.tsv`, so the core asks before closing such a
//! pane, a close takes the row away, and the next shell process takes
//! the binds over.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use marspot_term::kept_panes::{self, Kept};
use marspot_term::{lx_info, lx_warn};

use super::{Ident, ident};
use crate::plugins::cold_restore as cold;

const BIND_RETRY: Duration = Duration::from_secs(2);
const BIND_RETRY_MAX: Duration = Duration::from_secs(60);

/// A bind still to write.
pub(super) struct Retry {
    pub(super) sid: u64,
    /// The row as it was when its pane was opened.
    pub(super) row: Kept,
    pub(super) next: Instant,
    /// The wait before this try; the next failure waits twice as long.
    wait: Duration,
}

#[derive(Default)]
pub(super) struct Binds {
    pub(super) retries: HashMap<Ident, Retry>,
    /// What `kept-panes-pending.tsv` holds as last written.
    written: Vec<(Kept, u64)>,
}

impl Binds {
    /// The binds a shell process before this one left pending, all due now.
    pub(super) fn load() -> Self {
        let mut b = Self::default();
        for (row, sid) in kept_panes::read_pending() {
            b.retries.insert(ident(&row), Retry { sid, row: row.clone(), next: Instant::now(), wait: BIND_RETRY });
            b.written.push((row, sid));
        }
        b
    }

    /// When the first retry is due.
    pub(super) fn due(&self) -> Option<Instant> {
        self.retries.values().map(|r| r.next).min()
    }

    /// The pending binds, by row.
    pub(super) fn pending(&self) -> HashMap<Ident, u64> {
        self.retries.iter().map(|(id, r)| (id.clone(), r.sid)).collect()
    }

    /// A pane opened again for `row` as `sid`: on file as pending before
    /// the bind is tried, so a close of the new pane while the bind waits
    /// for the lock asks first and takes the row away.  Whether the rows
    /// file was written.
    pub(super) fn opened(&mut self, row: Kept, sid: u64) -> bool {
        self.retries.insert(ident(&row), Retry { sid, row: row.clone(), next: Instant::now(), wait: Duration::ZERO });
        if let Some(old) = row.sid {
            crate::plugins::handoff::launch_flags::moved(old, sid);
        }
        self.write();
        self.bind_now(row, sid)
    }

    /// Write pane `sid` into `row`; on failure it is kept for the next
    /// try.  Whether the file was written.
    pub(super) fn bind_now(&mut self, row: Kept, sid: u64) -> bool {
        let id = ident(&row);
        match bind(&id, sid) {
            Ok(found) => {
                self.retries.remove(&id);
                lx_info!("kept.bound", &format!("pane {sid} bound to {id:?} (row there: {found})"));
                found
            }
            Err(e) => {
                let wait = self.retries.get(&id).map_or(BIND_RETRY, |r| (r.wait * 2).clamp(BIND_RETRY, BIND_RETRY_MAX));
                lx_warn!("kept.bind_failed", &format!("pane {sid} for {id:?}: {e}; tried again in {}s", wait.as_secs()));
                self.retries.insert(id, Retry { sid, row, next: Instant::now() + wait, wait });
                false
            }
        }
    }

    /// Try again every bind that is due; whether the file was written,
    /// and whether a bind was dropped because its pane went.
    pub(super) fn retry_due(&mut self) -> (bool, bool) {
        let now = Instant::now();
        let due: Vec<(Ident, u64, Kept)> = self.retries.iter().filter(|(_, r)| r.next <= now).map(|(id, r)| (id.clone(), r.sid, r.row.clone())).collect();
        let (mut wrote, mut dropped) = (false, false);
        for (id, sid, row) in due {
            if cold::pane_open(sid) {
                wrote |= self.bind_now(row, sid);
            } else {
                self.retries.remove(&id);
                lx_info!("kept.bind_dropped", &format!("pane {sid} for {id:?} is gone before its bind was written"));
                dropped = true;
            }
        }
        (wrote, dropped)
    }

    /// Drop the binds whose row is gone from `rows`: it was taken out,
    /// or the pane opened for it was closed.
    pub(super) fn keep_rows(&mut self, rows: &[Kept]) -> bool {
        let before = self.retries.len();
        self.retries.retain(|id, _| rows.iter().any(|r| ident(r) == *id));
        before != self.retries.len()
    }

    /// Bring `kept-panes-pending.tsv` up to the binds pending now.
    pub(super) fn write(&mut self) {
        let mut now: Vec<(Kept, u64)> = self.retries.values().map(|r| (r.row.clone(), r.sid)).collect();
        marspot_sort::by_key(&mut now, |(_, s)| *s);
        if now == self.written {
            return;
        }
        match kept_panes::write_pending(&now) {
            Ok(()) => self.written = now,
            Err(e) => lx_warn!("kept.pending_not_written", &format!("{e}")),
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
                refit(&mut rows[i].extra, sid);
                (true, true)
            }
            None => (false, false),
        })
    })
}

/// The code pane `sid` got, and where it was opened: under its parent,
/// or as a top pane when that parent was gone.
fn refit(e: &mut marspot_term::kept_panes::Extra, sid: u64) {
    if let Ok(code) = marspot_term::pane_code::code_for(sid) {
        e.code = Some(code);
    }
    if let Ok(entry) = marspot_term::session_registry::read_session_entry(sid) {
        e.shadow = entry.shadow_of != 0;
        e.parent = (entry.shadow_of != 0).then_some(entry.shadow_of);
    }
}
