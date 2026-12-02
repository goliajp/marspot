//! A pane of codex, gemini or kimi in a login flow (the switch rules'
//! P4a): while a login process runs in the pane and for two minutes
//! after, for two minutes after the account's credential file appeared
//! or changed account (`creds::CredFiles`), and while its screen shows
//! a login screen.  A screen login left without a success screen
//! (cancelled, or the agent gone from the pane) is over at once; one
//! whose success screen showed counts two minutes past it, and so does
//! one during which a login process ran, or the credential file was
//! written (codex and gemini show no success text, so a re-login with
//! the same account is seen only there).  Taken
//! generously: a pane wrongly read as logging in only stays where it is
//! for a while.

use marspot_term::id_hash::IdMap;
use std::path::PathBuf;

use marspot_adapters::login::{self, AFTER_LOGIN_S, LONGEST_LOGIN_S, Screen, ScreenFlow};

use super::creds::CredFiles;

/// What shows pane `session`'s login at `now`, when anything does: a
/// login process of `agent` (since its start), or one of `files`
/// showing a login within the last two minutes (since then).
pub(crate) fn seen_now(agent: &str, session: Option<&crate::observe::Session>, creds: &mut CredFiles, files: &[PathBuf], now: i64) -> Option<(i64, &'static str)> {
    let procs = session.into_iter().flat_map(|s| s.descendants.iter());
    let by_proc = procs.filter(|p| p.argv.as_deref().is_some_and(|a| login::login_argv(agent, a))).map(|p| p.row.start_unix as i64).min();
    if let Some(at) = by_proc {
        return Some((at, "process"));
    }
    files.iter().filter_map(|f| creds.login_at(f, now)).max().map(|at| (at, "file"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Login {
    pub(crate) since: i64,
    pub(crate) by: &'static str,
    /// When it was last seen; a process or file login counts two
    /// minutes past that.
    last: i64,
    /// A screen login: when its success screen was first seen.
    done: Option<i64>,
    /// A screen login: when a login process or the credential file last
    /// showed it; it counts two minutes past that.
    after: Option<i64>,
}

/// The panes in a login flow.  Bounded by the panes.
///
/// A screen login has no upper limit in time while its screen keeps
/// showing: the pane sits idle at a login screen, so holding it costs
/// nothing, and the login ends as soon as the screen changes or the
/// agent leaves the pane (`screen`).  Only a process or file login
/// never seen to end is cut off, `LONGEST_LOGIN_S` after its start.
#[derive(Debug, Default)]
pub(crate) struct Logins {
    on: IdMap<u64, Login>,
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
                let l = Login { since: at, by, last: if by == "file" { at } else { now }, done: None, after: None };
                self.on.insert(sid, l);
                Some(Change::On(l))
            }
            (Some((at, by)), Some(l)) => {
                let t = if by == "file" { at } else { now };
                l.last = l.last.max(t);
                if l.by == "screen" && by != "screen" {
                    l.after = l.after.max(Some(t));
                }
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

    /// Pane `sid`'s screen login read again at `now`: `shown` is what
    /// its screen shows of a login, `None` too once the agent has left
    /// the pane.
    pub(crate) fn screen(&mut self, sid: u64, shown: Option<Screen>, now: i64) -> Option<Change> {
        let l = self.on.get_mut(&sid)?;
        match ScreenFlow::next(Some(ScreenFlow { since: l.since, done: l.done }), shown, now) {
            Some(f) => {
                l.done = f.done;
                None
            }
            None if l.after.is_some_and(|a| now - a < AFTER_LOGIN_S) => None,
            None => {
                let l = *l;
                self.on.remove(&sid);
                Some(Change::Off(l))
            }
        }
    }

    /// Pane `sid`'s credential file was written at `at`: a screen login
    /// that started by then is done.
    pub(crate) fn written(&mut self, sid: u64, at: i64) {
        if let Some(l) = self.on.get_mut(&sid).filter(|l| l.by == "screen" && at >= l.since) {
            l.after = l.after.max(Some(at));
        }
    }

    /// What showed pane `sid`'s login first.
    pub(crate) fn by(&self, sid: u64) -> Option<&'static str> {
        self.on.get(&sid).map(|l| l.by)
    }

    /// Pane `sid`'s login as if it had started and last shown `secs`
    /// earlier.
    #[cfg(test)]
    pub(crate) fn age(&mut self, sid: u64, secs: i64) {
        if let Some(l) = self.on.get_mut(&sid) {
            l.since -= secs;
            l.last -= secs;
            l.done = l.done.map(|d| d - secs);
            l.after = l.after.map(|a| a - secs);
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
