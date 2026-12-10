//! Cold restore for the agents whose session is resumed by its id on
//! the command line alone, with no daemon to ask: gemini and kimi.
//!
//! As for codex: each pane's last session, the home it ran under, its
//! directory, model and shell are kept on disk (`last_bound.tsv` in the
//! agent plugin's directory) while the agent runs; after the machine
//! restarts, a pane that comes back with a new shell that is idle,
//! young and untouched gets the session resumed under the home it ran
//! under.  When a row goes and the pace restores start at are the same
//! for every agent (`plugins::cold_restore`).

use marspot_term::id_hash::{IdMap, IdSet};
use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use marspot_proc::{ProcId, ProcRow};

use crate::observe::{Observation, Session};
use crate::plugins::cold_restore::{self as cold, ColdRow, Held, Pace, PaneNow, Unbound, CAP};
use crate::plugins::handoff::launch_line::{self, Launch, Resume};
use crate::plugins::handoff::Agent;
use crate::plugins::{handoff, kimi, launches, pty_op, LogLevel, PluginHost};

pub(crate) const FILE: &str = "last_bound.tsv";
/// Most rows kept; the oldest goes.  One per pane.
pub(crate) const ROWS_CAP: usize = 128;

/// The agent a [`Cold`] puts back.
#[derive(Clone, Copy)]
pub(crate) struct Kind {
    pub(crate) agent: Agent,
    pub(crate) op_name: &'static str,
    pub(crate) looks_like: fn(&ProcRow) -> bool,
    /// The agent runs anywhere in the pane, from what the observer read.
    pub(crate) in_pane: fn(&Session) -> bool,
}

/// The last session a pane ran, and the shell it ran under.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LastSession {
    pub(crate) sid: u64,
    pub(crate) session: String,
    pub(crate) home: String,
    pub(crate) cwd: Option<String>,
    pub(crate) model: Option<String>,
    pub(crate) shell: ProcId,
}

impl ColdRow for LastSession {
    fn sid(&self) -> u64 {
        self.sid
    }
    fn shell(&self) -> ProcId {
        self.shell
    }
}

/// A pane running the agent this tick, its session known.
pub(crate) struct Bound {
    pub(crate) sid: u64,
    pub(crate) session: String,
    pub(crate) home: String,
    pub(crate) cwd: Option<String>,
    pub(crate) model: Option<String>,
}

#[path = "cold_resume_rows.rs"]
mod rows;
pub(crate) use rows::{decode, encode, row_of};
use rows::upsert;

/// One agent plugin's cold-restore state.
pub(crate) struct Cold {
    pub(crate) kind: Kind,
    pub(crate) rows: Vec<LastSession>,
    gone_since: IdMap<u64, Instant>,
    /// Sessions a restore was started for by this process: once each.
    tried: HashSet<String>,
    /// Panes whose restore this plugin started and has not seen end.
    running: IdSet<u64>,
    pub(crate) pace: Pace,
    pub(crate) last_input: fn(u64) -> Option<SystemTime>,
    pub(crate) ends: Arc<Mutex<Vec<(u64, pty_op::OpOutcome)>>>,
}

impl Cold {
    pub(crate) fn new(kind: Kind) -> Cold {
        Cold {
            kind,
            rows: Vec::new(),
            gone_since: IdMap::default(),
            tried: HashSet::new(),
            running: IdSet::default(),
            pace: Pace::default(),
            last_input: cold::hub_last_input,
            ends: Arc::default(),
        }
    }

    pub(crate) fn load(&mut self, host: &dyn PluginHost) {
        if let Ok(text) = host.state_dir().and_then(|d| Ok(std::fs::read_to_string(d.join(FILE))?)) {
            self.rows = decode(&text);
        }
    }

    fn persist(&self, host: &dyn PluginHost) {
        let Ok(dir) = host.state_dir() else { return };
        if let Err(e) = handoff::write_atomic(&dir.join(FILE), encode(&self.rows).as_bytes()) {
            host.log(LogLevel::Warn, "cold_restore.persist_failed", &format!("{e}"));
        }
    }

    fn has_agent(&self, s: &Session) -> bool {
        (self.kind.in_pane)(s)
    }

    /// Rows waiting on a pane whose session process runs without the
    /// agent: the tick has to keep coming until they are settled.
    pub(crate) fn pending(&self, obs: &Observation) -> bool {
        let waits = |sid: u64| self.running.contains(&sid) || !self.pace.claimed(sid);
        self.rows.iter().any(|r| waits(r.sid) && obs.session(r.sid).is_some_and(|s| s.live && s.shell.is_some() && !self.has_agent(s)))
    }

    /// Everything a tick does; `bound` the panes whose session is known,
    /// `with_agent` every pane running the agent.
    pub(crate) fn tick(&mut self, host: &dyn PluginHost, obs: &Observation, bound: &[Bound], with_agent: &IdSet<u64>) {
        self.settle(host);
        self.note(host, obs, bound, with_agent);
        let (last_input, in_pane) = (self.last_input, self.kind.in_pane);
        let pane_now = |s: &Session| -> Option<PaneNow> {
            let idle_shell = s.front().is_none() && !in_pane(s);
            Some(PaneNow { shell: s.shell?, idle_shell, last_input: last_input(s.entry.id) })
        };
        let fresh = |sid: u64| {
            if !cold::owed_shell(&pane_now(obs.session(sid)?)?, SystemTime::now()) {
                return None;
            }
            pane_now(crate::observe::shared().fresh(crate::observe::NOW).session(sid)?)
        };
        self.restore(host, obs, bound, with_agent, fresh);
    }

    pub(crate) fn note(&mut self, host: &dyn PluginHost, obs: &Observation, bound: &[Bound], with_agent: &IdSet<u64>) {
        let shell = |sid: u64| obs.session(sid).and_then(|s| s.shell);
        let mut dirty = false;
        let helpers = (!bound.is_empty()).then(|| crate::plugins::claudecode::with_helpers::HelperRoles::of_observation(obs));
        for b in bound.iter().filter(|b| !helpers.as_ref().is_some_and(|h| h.is_helper(b.sid))) {
            if let Some(row) = shell(b.sid).and_then(|sh| row_of(b, sh)) {
                dirty |= upsert(&mut self.rows, row);
            }
        }
        let u = Unbound { bound: &|sid| with_agent.contains(&sid), listed: &cold::pane_open, shell: &shell, last_input: &self.last_input, now: Instant::now(), wall: SystemTime::now() };
        let dropped = cold::forget(&mut self.rows, &mut self.gone_since, &u);
        for sid in &dropped {
            host.log(LogLevel::Info, "cold_restore.forget", &format!("pane {sid}: closed, its agent left it, or its new shell is past the window or was typed into"));
        }
        if dirty || !dropped.is_empty() {
            self.persist(host);
        }
    }

    /// Start the restore of at most one pane that is owed one.
    pub(crate) fn restore(&mut self, host: &dyn PluginHost, obs: &Observation, bound: &[Bound], with_agent: &IdSet<u64>, pane: impl Fn(u64) -> Option<PaneNow>) {
        let open: HashSet<&str> = bound.iter().map(|b| b.session.as_str()).collect();
        let mut waiting: Vec<&LastSession> = self
            .rows
            .iter()
            .filter(|r| obs.session(r.sid).is_some_and(|s| s.live) && !with_agent.contains(&r.sid))
            .filter(|r| !open.contains(r.session.as_str()) && !self.tried.contains(&r.session) && !self.pace.claimed(r.sid))
            .collect();
        if waiting.is_empty() {
            return;
        }
        match self.pace.may_start() {
            Ok(()) => {}
            Err(Held::Capped { first: true }) => {
                return host.log(LogLevel::Warn, "cold_restore.cap", &format!("{CAP} restores started; the rest are left to the person"));
            }
            Err(_) => return,
        }
        marspot_sort::by_key(&mut waiting, |r| r.sid);
        let wall = SystemTime::now();
        let Some((row, now)) = waiting.into_iter().find_map(|r| pane(r.sid).filter(|p| cold::owed(r, Some(p), wall)).map(|p| (r.clone(), p))) else {
            return;
        };
        if !self.pace.claim(row.sid) {
            return;
        }
        self.tried.insert(row.session.clone());
        self.start(host, &row, now.shell);
    }

    fn start(&mut self, host: &dyn PluginHost, row: &LastSession, shell: ProcId) {
        let sid = row.sid;
        let Some(op) = restore_op(self.kind, row, shell) else {
            host.log(LogLevel::Warn, "cold_restore.no_line", &format!("pane {sid}: its resume line cannot be built; not tried again"));
            return self.drop_row(host, sid);
        };
        let ends = Arc::clone(&self.ends);
        let op = op.on_end(Arc::new(move |o| ends.lock().unwrap().push((sid, o.clone()))));
        let line = format!("pane {sid}: resuming {} on {} (the account it ran on) model={}", row.session, launches::account_of_home(Some(&row.home)), row.model.as_deref().unwrap_or("-"));
        match host.submit_pty_op(sid, op) {
            Ok(()) => {
                self.pace.note_start();
                self.running.insert(sid);
                host.log(LogLevel::Info, "cold_restore.start", &line);
            }
            Err(e) => {
                host.log(LogLevel::Warn, "cold_restore.submit_failed", &format!("pane {sid}: {e}; not tried again"));
                self.drop_row(host, sid);
            }
        }
    }

    fn drop_row(&mut self, host: &dyn PluginHost, sid: u64) {
        self.rows.retain(|r| r.sid != sid);
        self.persist(host);
    }

    /// Forget the row of every pane whose restore did not bring the
    /// agent back: the next start of this process does not try it again.
    pub(crate) fn settle(&mut self, host: &dyn PluginHost) {
        let ended = std::mem::take(&mut *self.ends.lock().unwrap());
        for (sid, _) in &ended {
            self.running.remove(sid);
        }
        let failed: Vec<_> = ended.into_iter().filter(|(_, o)| !o.is_done()).collect();
        for (sid, outcome) in &failed {
            host.log(LogLevel::Warn, "cold_restore.failed", &format!("pane {sid}: {outcome:?}; not tried again"));
            self.rows.retain(|r| r.sid != *sid);
        }
        if !failed.is_empty() {
            self.persist(host);
        }
    }
}

/// Type the resume line at the pane's idle shell and hold the restored
/// picture until the agent has drawn; the codex restore's steps.
pub(crate) fn restore_op(kind: Kind, row: &LastSession, shell: ProcId) -> Option<pty_op::PtyOp> {
    let flags = handoff::launch_flags::for_start(Some(row.sid), kind.agent, row.cwd.as_deref());
    let words = flags.words();
    let launch = Launch { resume: Resume::Id(&row.session), model: row.model.as_deref(), flags: &words };
    let home = Path::new(&row.home);
    let command = || launch_line::agent_command(kind.agent, home, &launch);
    let command = match kind.agent {
        // a kimi resumed on a session that set no mode takes its home's
        // default, which may ask less than the pane did
        Agent::Kimi => match kimi::restart(kimi::Restart::Session { home, id: &row.session }, command) {
            Ok(c) => c,
            Err(why) => {
                let card = pty_op::card::Card::new(marspot::shell_proto::BusyVerb::Restoring)
                    .why(marspot::shell_proto::BusyWhy::MachineRestarted, "", "")
                    .of(kind.agent.key(), row.model.as_deref(), row.cwd.as_deref());
                return Some(kimi::refused_op(kind.op_name, card, kind.agent.key(), why));
            }
        },
        _ => command()?,
    };
    let line = command.in_dir(row.cwd.clone()).clear_screen_first(true).to_bytes()?;
    let (pid, looks) = (shell.pid, kind.looks_like);
    let from = cold::started(shell);
    flags.op(
        pty_op::PtyOp::new(kind.op_name)
            .hold_screen(true)
            .card(pty_op::card::Card::restore(kind.agent.key(), row.model.as_deref(), row.cwd.as_deref(), &row.session))
            .step(pty_op::Step::stop_if_process(pid, looks))
            .step(pty_op::Step::await_shell(pid).timeout(Duration::from_secs(5)))
            .step(pty_op::Step::stop_if_process(pid, looks))
            .step(pty_op::Step::untouched(from, from + cold::WINDOW))
            .step(pty_op::Step::send(line).named("resume").at_shell(pid))
            .step(pty_op::Step::await_process(pid, looks).timeout(Duration::from_secs(20)))
            .step(pty_op::Step::watch_process(pid, looks))
            .step(pty_op::Step::await_quiet(Duration::from_millis(1500)).after_bytes(2048).timeout(Duration::from_secs(30)).or_drawn_late().named("first_frame")),
    )
}

#[cfg(test)]
#[path = "cold_resume_tests.rs"]
mod tests;
