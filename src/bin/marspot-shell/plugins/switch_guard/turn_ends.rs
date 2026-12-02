//! When gemini's and kimi's turns ended, as their own hooks told the
//! message process (gemini's `AfterAgent`, kimi's `Stop` with nothing
//! left to hand over): read from the message process's turn cache, by
//! session, and read again only when that file changed.
//!
//! Nothing is read while no message process runs, or one from before
//! turn ends were kept: a start by hand then holds its pane until its
//! process ends, a refusal or its week.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::SystemTime;

use marspot_peer::mail::turns::{self, Ends};

pub(crate) struct HookTurns {
    dir: PathBuf,
    modified: Option<SystemTime>,
    by_session: HashMap<String, Ends>,
}

impl Default for HookTurns {
    fn default() -> Self {
        HookTurns::at(crate::plugins::peerbus::mail_dir())
    }
}

impl HookTurns {
    /// The turn cache of the message process in `dir`.
    pub(crate) fn at(dir: PathBuf) -> Self {
        HookTurns { dir, modified: None, by_session: HashMap::new() }
    }

    /// What the hooks of `session` said of its turns' ends.
    pub(crate) fn ended(&mut self, session: &str) -> Option<Ends> {
        let modified = std::fs::metadata(self.dir.join("turns.state")).and_then(|m| m.modified()).ok();
        if modified != self.modified {
            self.modified = modified;
            self.by_session = turns::ends(&self.dir);
        }
        self.by_session.get(session).copied()
    }
}

/// Unix seconds of a time the message process gives in milliseconds.
pub(crate) fn secs(ms: i64) -> i64 {
    ms.div_euclid(1000)
}
