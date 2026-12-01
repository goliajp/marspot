//! A pane of codex, gemini or kimi in a login flow (the switch rules'
//! P4a): while a login process runs in the pane, while its screen shows
//! a login screen, and for two minutes after either, or after the
//! account's login file was written.  Taken generously: a pane wrongly
//! read as logging in only stays where it is for a while.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::UNIX_EPOCH;

use marspot_adapters::login::{self, AFTER_LOGIN_S, LONGEST_LOGIN_S};

/// What shows pane `session`'s login at `now`, when anything does: a
/// login process of `agent` (since its start), or one of `files`
/// written within the last two minutes (since it was written).
pub(crate) fn seen_now(agent: &str, session: Option<&crate::observe::Session>, files: &[PathBuf], now: i64) -> Option<(i64, &'static str)> {
    let procs = session.into_iter().flat_map(|s| s.descendants.iter());
    let by_proc = procs.filter(|p| p.argv.as_deref().is_some_and(|a| login::login_argv(agent, a))).map(|p| p.row.start_unix as i64).min();
    if let Some(at) = by_proc {
        return Some((at, "process"));
    }
    let written = |f: &PathBuf| std::fs::metadata(f).ok()?.modified().ok()?.duration_since(UNIX_EPOCH).ok().map(|d| d.as_secs() as i64);
    files.iter().filter_map(written).filter(|at| now - at < AFTER_LOGIN_S).max().map(|at| (at, "file"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Login {
    pub(crate) since: i64,
    pub(crate) by: &'static str,
    /// When it was last seen; it counts two minutes past that.
    last: i64,
}

/// The panes in a login flow.  Bounded by the panes.
#[derive(Debug, Default)]
pub(crate) struct Logins {
    on: HashMap<u64, Login>,
}

/// A login's start or end, to be said.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    On(Login),
    Off(Login),
}

impl Logins {
    /// What pane `sid` shows at `now`: `seen`, when anything does.
    pub(crate) fn read(&mut self, sid: u64, seen: Option<(i64, &'static str)>, now: i64) -> Option<Change> {
        match (seen, self.on.get_mut(&sid)) {
            (Some((at, by)), None) => {
                let l = Login { since: at, by, last: if by == "file" { at } else { now } };
                self.on.insert(sid, l);
                Some(Change::On(l))
            }
            (Some((at, by)), Some(l)) => {
                l.last = l.last.max(if by == "file" { at } else { now });
                None
            }
            (None, Some(l)) if now - l.last >= AFTER_LOGIN_S || now - l.since >= LONGEST_LOGIN_S + AFTER_LOGIN_S => {
                let l = *l;
                self.on.remove(&sid);
                Some(Change::Off(l))
            }
            _ => None,
        }
    }

    pub(crate) fn since(&self, sid: u64) -> Option<i64> {
        self.on.get(&sid).map(|l| l.since)
    }

    pub(crate) fn sids(&self) -> Vec<u64> {
        self.on.keys().copied().collect()
    }

    pub(crate) fn retain(&mut self, live: impl Fn(u64) -> bool) {
        self.on.retain(|sid, _| live(*sid));
    }
}
