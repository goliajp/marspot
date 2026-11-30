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
//! kept panes.  The tick touches no file: what the files and the
//! session directories say comes from the keeper's thread.

mod bind;
mod decide;
mod io;
mod line;
mod reopen;
pub(crate) mod state;

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant, SystemTime};

use marspot_term::kept_panes::Kept;

use super::cold_restore::{self as cold, Held, Pace};
use super::{LogLevel, Plugin, PluginError, PluginHost, PluginMetadata, TickDue, PLUGIN_API_VERSION};
use crate::observe::Observation;
use decide::{decide, Act, Seen};
use io::{Io, Opener};
use line::{agent_of, looks_like, start_op};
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
    open: HashSet<u64>,
    /// The pane.keep change count last acted on.
    changes: u64,
    /// The observer's count of walks that found the panes changed, as
    /// of the last pass: a program coming to the front of a kept pane
    /// is a reason to look again before any deadline.
    walks: u64,
    /// Panes the keeper opened in this process.
    opened_here: HashSet<u64>,
    /// Panes the keeper is done starting an agent in, in this process:
    /// started, or found started by the cold restore.  Once each.
    started: HashSet<u64>,
    /// Panes it said it leaves alone, so that is said once.
    left: HashSet<u64>,
    /// Shells typed into, kept across shell processes.
    touched: Touched,
    tries: HashMap<Ident, Tries>,
    /// When each kept pane was first seen gone.
    gone: HashMap<Ident, Instant>,
    /// When each kept pane was first seen with no session process.
    dead: HashMap<u64, Instant>,
    pace: Pace,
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
            open: HashSet::new(),
            changes: crate::pane_control::ops_keep::changes(),
            walks: crate::observe::changes(),
            opened_here: HashSet::new(),
            started: HashSet::new(),
            left: HashSet::new(),
            touched: Touched::default(),
            tries: HashMap::new(),
            gone: HashMap::new(),
            dead: HashMap::new(),
            pace: Pace::default(),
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

    fn seen(&mut self, obs: &Observation, k: &Kept) -> Seen {
        let Some(sid) = k.sid.filter(|s| self.open.contains(s)) else { return Seen::default() };
        let Some(s) = obs.session(sid).filter(|s| s.live) else { return Seen { open: true, ..Seen::default() } };
        let Some(shell) = s.shell else { return Seen { open: true, ..Seen::default() } };
        let from = cold::started(shell);
        let by_hub = cold::hub_last_input(sid).is_some_and(|t| t >= from);
        if by_hub {
            let rows = &self.rows;
            if let Some(text) = self.touched.note(sid, shell, |s| rows.iter().any(|r| r.sid == Some(s)))
                && let (Some(io), Some(path)) = (&self.io, self.touched.path())
            {
                io.write_touched(path.clone(), text);
            }
        }
        let agent = agent_of(&k.agent).is_some_and(|a| s.agent(|p| looks_like(a)(&p.row)).is_some());
        Seen {
            open: true,
            live: true,
            front: s.front().is_some(),
            agent,
            typed: by_hub || self.touched.has(sid, shell),
            shell_age: SystemTime::now().duration_since(from).unwrap_or_default(),
            opened_here: self.opened_here.contains(&sid),
        }
    }

    /// Start `k`'s agent in pane `sid`; when to look again, None when
    /// there is nothing more to do until the panes change.
    fn start(&mut self, host: &dyn PluginHost, obs: &Observation, k: &Kept, sid: u64, seen: &Seen) -> Option<Instant> {
        if self.started.contains(&sid) {
            return None;
        }
        match self.pace.may_start() {
            Ok(()) => {}
            Err(Held::Stagger) => return self.pace.stagger_ends(),
            Err(Held::Capped { .. }) => {
                if !std::mem::replace(&mut self.capped_said, true) {
                    host.log(LogLevel::Warn, "capped", &format!("this shell started {} agents already; kept panes wait for the next shell", cold::CAP));
                }
                return None;
            }
        }
        let shell = obs.session(sid).and_then(|s| s.shell)?;
        if !self.pace.claim(sid) {
            // a cold restore took this pane; past its window the pane is
            // the keeper's again
            if seen.shell_age < cold::WINDOW {
                return Some(Instant::now() + cold::WINDOW.saturating_sub(seen.shell_age));
            }
        }
        self.started.insert(sid);
        let Some(op) = start_op(k, sid, shell) else {
            host.log(LogLevel::Warn, "no_line", &format!("pane {sid}: {} cannot be started (no account, or a line that cannot be quoted)", k.agent));
            return None;
        };
        match host.submit_pty_op(sid, op) {
            Ok(()) => {
                self.pace.note_start();
                host.log(LogLevel::Info, "start", &format!("pane {sid}: starting {} in {}", k.agent, k.cwd));
            }
            Err(e) => host.log(LogLevel::Warn, "submit_failed", &format!("pane {sid}: {e}")),
        }
        None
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
        self.look(host, &crate::observe::shared().latest());
    }

    fn init(&mut self, host: &dyn PluginHost) -> Result<(), PluginError> {
        // the keeper's thread loads touched.tsv before its first read
        let io = Io::start(host.state_dir()?)?;
        io.reread(true);
        self.io = Some(io);
        Ok(())
    }

    fn stop(&mut self, _host: &dyn PluginHost) {
        self.io = None;
    }
}

impl KeptPlugin {
    /// A tick: what the keeper's thread found, then one pass.
    fn look(&mut self, host: &dyn PluginHost, obs: &Observation) {
        let Some(io) = &self.io else { return };
        self.walks = crate::observe::changes();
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
