//! When each pane's quota dialog was first seen, so that its time, and
//! a "reset after" in it, does not move with every read.
//!
//! A dialog still up after a shell restart was first seen by the shell
//! before: the usage feed holds that refusal, and it keeps its time
//! while it stands, its gemini started before it and the session file
//! has not been written since.  gemini writes nothing while the dialog
//! waits for an answer, so a write after it is a turn after it, and a
//! dialog then is a refusal of its own.

use marspot_term::id_hash::IdMap;
use std::time::{SystemTime, UNIX_EPOCH};

use super::quota::Scope;
use crate::plugins::usage::gemini::Refused;

/// How long a refusal with no reset gemini gave stands, as the usage
/// feed keeps it.
const DAY_S: i64 = 86_400;

#[derive(Default)]
pub(super) struct DialogClock {
    /// Per pane, while its dialog stays up on the same gemini: the
    /// gemini's start, the dialog's scope, when it was first seen.
    since: IdMap<u64, (i64, Scope, i64)>,
    /// The refusals standing in the usage feed when the shell started.
    pub(super) before: Vec<Refused>,
}

/// The pane a dialog is on: its account, when its gemini started, when
/// its session file was last written.
pub(super) struct On {
    pub profile: u8,
    pub started: i64,
    pub written: Option<SystemTime>,
}

impl DialogClock {
    /// The time of the dialog of `scope` on pane `sid`, seen at `now`.
    pub(super) fn at(&mut self, sid: u64, on: &On, scope: &Scope, now: i64) -> i64 {
        if let Some((_, _, t)) = self.since.get(&sid).filter(|(by, s, _)| *by == on.started && s == scope) {
            return *t;
        }
        let t = self.earlier(on, scope, now).unwrap_or(now);
        self.since.insert(sid, (on.started, scope.clone(), t));
        t
    }

    /// The earliest refusal of the feed at start that this dialog is.
    fn earlier(&self, on: &On, scope: &Scope, now: i64) -> Option<i64> {
        let written = on.written?.duration_since(UNIX_EPOCH).ok()?.as_secs() as i64;
        let stands = |r: &Refused| r.resets.map_or(r.at + DAY_S > now, |t| t > now);
        let same = |r: &&Refused| r.profile == on.profile && r.scope == *scope && r.at >= on.started && r.at > written && stands(r);
        self.before.iter().filter(same).map(|r| r.at).min()
    }

    /// Reads the refusals standing in the usage feed, once, as the shell
    /// starts.
    pub(super) fn load(&mut self, now: i64) {
        let body = std::fs::read_to_string(marspot::gemini_usage::own_feed_path()).unwrap_or_default();
        self.before = crate::plugins::usage::gemini::standing_in(&body, now);
    }

    pub(super) fn gone(&mut self, sid: u64) {
        self.since.remove(&sid);
    }

    pub(super) fn retain(&mut self, live: &[u64]) {
        self.since.retain(|sid, _| live.contains(sid));
    }

    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.since.is_empty()
    }
}
