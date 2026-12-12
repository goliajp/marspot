//! A kept pane that is gone, or whose session process does not come
//! back, is opened again on the keeper's thread; what each open came to.

use std::time::Instant;

use marspot_term::kept_panes::Kept;

use super::{ident, KeptPlugin, Tries, LIVE_WAIT, OPEN_AGAIN, OPEN_GRACE, OPEN_TRIES};
use crate::plugins::{LogLevel, PluginHost};

impl KeptPlugin {
    /// Take in what the keeper's thread found: the rows, and what the
    /// opens it ran came to.
    pub(super) fn take_found(&mut self, host: &dyn PluginHost, now: Instant) {
        let Some(io) = &self.io else { return };
        let f = io.found();
        if let Some(t) = f.touched {
            self.touched = t;
        }
        if let Some((sid, k, op)) = f.built {
            self.building = None;
            self.submit(host, &k, sid, op, now);
        }
        for (id, out) in f.opened {
            match out {
                Ok(sid) => {
                    self.opened_here.insert(sid);
                    self.gone.remove(&id);
                    self.tries.remove(&id);
                    host.log(LogLevel::Info, "opened", &format!("pane {sid}: {id:?} opened again"));
                }
                Err(e) => {
                    let failed = self.tries.get(&id).map_or(0, |t| t.failed) + 1;
                    let wait = OPEN_AGAIN * 2u32.pow(failed - 1);
                    self.tries.insert(id.clone(), Tries { failed, next: now + wait });
                    if failed >= OPEN_TRIES {
                        host.log(LogLevel::Warn, "open_given_up", &format!("{id:?}: {e}; not tried again until a pane.keep or the next shell"));
                    } else {
                        host.log(LogLevel::Warn, "open_failed", &format!("{id:?}: {e}; tried again in {}s", wait.as_secs()));
                    }
                }
            }
        }
        // a pane opened again whose bind is not written yet stands for its row
        self.rows = f.rows;
        for r in self.rows.iter_mut() {
            if let Some(sid) = f.pending.get(&ident(r)).filter(|s| f.open.contains(*s)) {
                r.sid = Some(*sid);
            }
        }
        self.read_at = f.read_at;
        self.open = f.open;
    }

    /// Open the kept pane `k` again once it has been gone `OPEN_GRACE`;
    /// when to look again, None when the keeper's thread knocks.
    pub(super) fn open(&mut self, host: &dyn PluginHost, k: &Kept, now: Instant) -> Option<Instant> {
        let id = ident(k);
        let since = *self.gone.entry(id.clone()).or_insert(now);
        if now < since + OPEN_GRACE {
            return Some(since + OPEN_GRACE);
        }
        if let Some(t) = self.tries.get(&id) {
            if t.failed >= OPEN_TRIES {
                return None;
            }
            if now < t.next {
                return Some(t.next);
            }
        }
        let io = self.io.as_ref()?;
        // the row must still be there in a read made after the grace began
        if self.read_at.is_none_or(|r| r < since + OPEN_GRACE) {
            io.reread(true);
            return None;
        }
        if io.open(id, k, self.opener.clone()) {
            host.log(LogLevel::Info, "open", &format!("{} in {} is gone; opening it again", k.agent, k.cwd));
        }
        None
    }

    /// A kept pane whose session is on record but whose process is not
    /// running: waited for `LIVE_WAIT`, then opened again.
    pub(super) fn not_back(&mut self, host: &dyn PluginHost, k: &Kept, sid: u64, now: Instant) -> Option<Instant> {
        let since = *self.dead.entry(sid).or_insert(now);
        if now < since + LIVE_WAIT {
            return Some(since + LIVE_WAIT);
        }
        if !self.gone.contains_key(&ident(k)) {
            host.log(LogLevel::Info, "not_back", &format!("pane {sid}: its session process is not back after {}s; opened again", LIVE_WAIT.as_secs()));
        }
        self.open(host, k, now)
    }
}
