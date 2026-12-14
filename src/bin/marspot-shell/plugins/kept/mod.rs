//! The keeper: every pane in `kept-panes.tsv` (`marspot_term::kept_panes`)
//! is kept open with its agent running.  A kept pane that is gone is
//! opened again in its directory under its name; one that is there with
//! an idle shell nobody typed into gets its agent started, after the
//! cold restore has had its chance to put the last conversation back.
//! A pane someone typed into, or with another program in front, is left
//! as it is and marked in the sidebar.  Starts go at the cold restore's
//! pace (`cold_restore::Pace`).  Nothing here runs on a clock of its
//! own: a pass is due at a computed moment, when the panes change, when
//! the keeper's thread (`io`) has news, or when a pane.keep changed the
//! kept panes.  The tick touches no file and takes no file lock: what
//! the files and the session directories say, and the line that starts
//! an agent on its account, come from the keeper's thread.

mod bind;
mod decide;
mod io;
mod line;
mod reopen;
mod seen;
mod start;
pub(crate) mod state;
pub(crate) mod trust;

use marspot_term::id_hash::{IdMap, IdSet};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use marspot_term::kept_panes::Kept;

use super::cold_restore::{self as cold, Pace};
use super::{LogLevel, Plugin, PluginError, PluginHost, PluginMetadata, TickDue, PLUGIN_API_VERSION};
use crate::observe::Observation;
use decide::{decide, Act};
use io::{Io, Opener};
use state::Touched;

/// How long a kept pane that could not be opened waits before the
/// second try; each try after that waits twice as long.
const OPEN_AGAIN: Duration = Duration::from_secs(60);

/// Tries at opening a kept pane before the keeper stops trying until a
/// pane.keep or the next shell process: past a minute, 2, 4 and 8.
const OPEN_TRIES: u32 = 5;

/// How long a kept pane is gone before it is opened again: a close in
/// the app takes its row away off the core's main thread, a moment
/// after the pane went.
const OPEN_GRACE: Duration = Duration::from_secs(3);

/// How long a kept pane whose session is still on record waits for its
/// session process to come back before it counts as gone.
const LIVE_WAIT: Duration = Duration::from_secs(120);

/// How long a kept pane whose own account cannot be used waits before
/// the keeper asks again; each wait after that is twice as long, up to
/// `ACCOUNT_AGAIN_MAX`.
const ACCOUNT_AGAIN: Duration = Duration::from_secs(60);
const ACCOUNT_AGAIN_MAX: Duration = Duration::from_secs(15 * 60);

/// A row while its session id changes: the session it was kept as (the
/// pane that is gone), or for a row written with none its fields.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Ident {
    Sid(u64),
    Bare(Option<String>, String, String),
}

pub(crate) fn ident(k: &Kept) -> Ident {
    match k.sid {
        Some(s) => Ident::Sid(s),
        None => Ident::Bare(k.name.clone(), k.cwd.clone(), k.agent.clone()),
    }
}

/// A kept pane waiting for its own account to become usable.
#[derive(Clone, Copy, Debug)]
struct Unusable {
    gap: Duration,
    next: Instant,
}

/// The tries at opening one kept pane.
#[derive(Clone, Copy, Debug)]
struct Tries {
    failed: u32,
    next: Instant,
}

pub struct KeptPlugin {
    io: Option<Io>,
    opener: Opener,
    /// The rows as last read, a row whose bind is pending taken to be
    /// the pane opened for it.
    rows: Vec<Kept>,
    read_at: Option<Instant>,
    /// The kept panes still open, as the keeper's thread last looked.
    open: IdSet<u64>,
    /// The pane.keep change count last acted on.
    changes: u64,
    /// The observer's count of walks that found the panes changed, as
    /// of the last pass: a program coming to the front of a kept pane
    /// is a reason to look again before any deadline.
    walks: u64,
    /// Panes the keeper opened in this process.
    opened_here: IdSet<u64>,
    /// Panes the keeper is done starting an agent in, in this process:
    /// started, or found started by the cold restore.  Once each; a pane
    /// whose own account could not be used leaves it to be asked again.
    started: IdSet<u64>,
    /// Panes whose own account could not be used, and when to ask again.
    unusable: IdMap<u64, Unusable>,
    /// Panes it said it leaves alone, so that is said once.
    left: IdSet<u64>,
    /// Shells typed into, kept across shell processes.
    touched: Touched,
    tries: HashMap<Ident, Tries>,
    /// When each kept pane was first seen gone.
    gone: HashMap<Ident, Instant>,
    /// When each kept pane was first seen with no session process.
    dead: IdMap<u64, Instant>,
    pace: Pace,
    /// The pane whose start line is being made on the keeper's thread.
    building: Option<u64>,
    capped_said: bool,
    /// When the next tick has something to do; None: not until an event.
    next: Option<Instant>,
}

impl Default for KeptPlugin {
    fn default() -> Self {
        Self {
            io: None,
            opener: io::real_opener(),
            rows: Vec::new(),
            read_at: None,
            open: IdSet::default(),
            changes: crate::pane_control::ops_keep::changes(),
            walks: crate::observe::changes(),
            opened_here: IdSet::default(),
            started: IdSet::default(),
            unusable: IdMap::default(),
            left: IdSet::default(),
            touched: Touched::default(),
            tries: HashMap::new(),
            gone: HashMap::new(),
            dead: IdMap::default(),
            pace: Pace::default(),
            building: None,
            capped_said: false,
            next: None,
        }
    }
}

/// Fold `b` into the soonest of `a`.
fn sooner(a: Option<Instant>, b: Option<Instant>) -> Option<Instant> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

impl KeptPlugin {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Plugin for KeptPlugin {
    fn metadata(&self) -> PluginMetadata {
        PluginMetadata { name: "kept", api_version: PLUGIN_API_VERSION, tick_interval_ms: 2000 }
    }

    /// Asleep while nothing is kept, or every kept pane runs its agent or is the person's (a pane's
    /// program ending or its session coming back wakes it).  News, a pane.keep, or panes the observer
    /// saw change while any pane is kept, is due on the cadence, a moment the registry keeps: one
    /// read afresh on every ask is never reached.
    fn tick_due(&self) -> TickDue {
        if self.io.as_ref().is_some_and(Io::news)
            || crate::pane_control::ops_keep::changes() != self.changes
            || (!self.rows.is_empty() && crate::observe::changes() != self.walks)
        {
            return TickDue::Cadence;
        }
        self.next.map_or(TickDue::Event, TickDue::At)
    }

    fn tick(&mut self, host: &dyn PluginHost) {
        self.tick_with(host, || crate::observe::shared().latest());
    }

    fn init(&mut self, host: &dyn PluginHost) -> Result<(), PluginError> {
        // the keeper's thread loads touched.tsv before its first read
        let io = Io::start(host.state_dir()?)?;
        io.reread(true);
        self.io = Some(io);
        self.forget_build();
        Ok(())
    }

    fn stop(&mut self, _host: &dyn PluginHost) {
        self.io = None;
        self.forget_build();
    }
}

impl KeptPlugin {
    /// A start whose line was being made on a keeper's thread that is
    /// gone never comes back: its pane may be started again.
    fn forget_build(&mut self) {
        if let Some(sid) = self.building.take() {
            self.started.remove(&sid);
        }
    }

    /// A tick on the observation `latest` gives.  The count of walks that
    /// changed is read before it: a walk landing between the two is newer
    /// than what this pass saw, and the next ask is due for it.
    fn tick_with(&mut self, host: &dyn PluginHost, latest: impl FnOnce() -> Arc<Observation>) {
        let walks = crate::observe::changes();
        self.look(host, &latest());
        self.walks = walks;
    }

    /// What the keeper's thread found, then one pass.
    fn look(&mut self, host: &dyn PluginHost, obs: &Observation) {
        let Some(io) = &self.io else { return };
        io.take_news();
        io.reread(false);
        let changes = crate::pane_control::ops_keep::changes();
        if changes != self.changes {
            // a pane.keep: every kept pane given up on is tried again
            self.changes = changes;
            self.tries.clear();
        }
        self.take_found(host, Instant::now());
        self.pass(host, obs);
    }

    /// One look at every kept pane, and what each is owed.
    fn pass(&mut self, host: &dyn PluginHost, obs: &Observation) {
        let now = Instant::now();
        let mut next: Option<Instant> = None;
        let mut marks = Vec::new();
        let rows = self.rows.clone();
        self.gone.retain(|id, _| rows.iter().any(|r| ident(r) == *id));
        self.tries.retain(|id, _| rows.iter().any(|r| ident(r) == *id));
        self.dead.retain(|sid, _| rows.iter().any(|r| r.sid == Some(*sid)));
        self.unusable.retain(|sid, _| rows.iter().any(|r| r.sid == Some(*sid)));
        for k in &rows {
            let seen = self.seen(obs, k);
            if seen.open {
                self.gone.remove(&ident(k));
            }
            if seen.live {
                k.sid.map(|s| self.dead.remove(&s));
            }
            let due = match (decide(&seen), k.sid) {
                (Act::Open, _) => self.open(host, k, now),
                (Act::Start, Some(sid)) => self.start(host, obs, k, sid, &seen),
                (Act::Wait, Some(sid)) if !seen.live => self.not_back(host, k, sid, now),
                (Act::Wait, _) => Some(now + cold::WINDOW.saturating_sub(seen.shell_age)),
                (Act::Leave, Some(sid)) => {
                    marks.push(sid);
                    if self.left.insert(sid) {
                        host.log(LogLevel::Info, "left_alone", &format!("pane {sid}: the kept {} does not run, and the pane is the person's; left as it is", k.agent));
                    }
                    None
                }
                _ => None,
            };
            next = sooner(next, due);
        }
        state::set_marks(marks);
        self.next = next;
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod bind_tests;

#[cfg(test)]
mod l3_tests;

#[cfg(test)]
mod pick_tests;

#[cfg(test)]
mod stop_tests;

#[cfg(test)]
mod tick_tests;

#[cfg(test)]
mod credits_tests;
