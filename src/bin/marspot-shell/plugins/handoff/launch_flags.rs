//! The extra flags a pane's agent runs with (a system prompt file, an
//! MCP config, another directory) that marspot passes again whenever it
//! starts that agent in the same pane itself: an account switch, a
//! move between agents, a restore after a restart, a kept pane opened
//! again.  Only the flags `allow::carried` lists, and the permission
//! mode `launch_mode.rs` carries.
//!
//! Kept per pane and agent, not per directory, so a helper started in
//! the same directory does not take them on.  A row is `seen` when it
//! was read from the argv of the agent running in the pane, `given`
//! when it came over the control socket (`pane.keep`, `pane.open`); a
//! seen argv with none of the flags does not wipe a given row's flags,
//! since a wrapper may start the agent without them showing (the mode
//! pair follows every seen argv, `launch_mode.rs`), and an agent that
//! marspot started with fewer flags than the row holds (a file that was
//! gone or not looked for in time, a line too long) leaves the row as
//! it is.
//!
//! The file `pane-flags.tsv` in the state root (`launch_flags_tsv.rs`)
//! holds the rows.  Only the shell writes it, whole; the main thread
//! never reads or writes it (`launch_flags_io.rs`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use marspot_proc::ProcId;
use marspot_peer::control::AgentKind;

use super::transcript::Agent;
use crate::observe::{Observation, Proc, Session};
use crate::plugins::helpers::allow;

#[path = "launch_flags_io.rs"]
mod io;
pub(crate) use io::of;
#[path = "launch_flags_tsv.rs"]
mod tsv;
pub(crate) use tsv::{decode, encode, minus};
#[path = "launch_carry.rs"]
mod carry;
#[path = "launch_check.rs"]
mod check;
#[path = "launch_mode.rs"]
mod mode;
pub(crate) use carry::{for_pane, for_start};
pub(crate) use mode::own_dropped;

/// Rows kept at most: well above the session cap times the agents.
pub(crate) const ROWS_CAP: usize = 256;

const FILE: &str = "pane-flags.tsv";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Given,
    Seen,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Row {
    pub(crate) sid: u64,
    pub(crate) agent: Agent,
    pub(crate) source: Source,
    /// `flag value` pairs.
    pub(crate) words: Vec<String>,
    /// The pairs of `words` marspot's latest start of this agent left
    /// out: an argv without just these is that start's, also after a
    /// restart of the shell.
    pub(crate) left_out: Vec<String>,
}

pub(crate) struct Table {
    path: PathBuf,
    rows: Vec<Row>,
    /// The flags marspot's own latest start of each pane's agent was
    /// given, until the observer sees the process it started.
    started: HashMap<(u64, &'static str), Vec<String>>,
}

static TABLE: Mutex<Option<Table>> = Mutex::new(None);

/// The agent process each pane's argv was last read from, and that
/// argv, so an argv is read once per process image: a process that
/// execs itself in place under new flags keeps its `ProcId`, and the
/// observer reads its argv again for the new image.  Only the observing
/// tick touches it.
static READ_FROM: Mutex<Option<HashMap<(u64, &'static str), (ProcId, Arc<[String]>)>>> = Mutex::new(None);

/// Whether `argv` of process `id` in the pane `key` names is new: another
/// process than the one last read there, or the same one under another
/// argv.  Remembers it when it is.
fn fresh(read: &mut HashMap<(u64, &'static str), (ProcId, Arc<[String]>)>, key: (u64, &'static str), id: ProcId, argv: &Arc<[String]>) -> bool {
    if let Some((was, a)) = read.get(&key)
        && *was == id
        && (Arc::ptr_eq(a, argv) || a == argv)
    {
        return false;
    }
    if read.len() >= ROWS_CAP {
        read.clear();
    }
    read.insert(key, (id, argv.clone()));
    true
}

pub(crate) fn kind(a: Agent) -> AgentKind {
    match a {
        Agent::Claude => AgentKind::Claude,
        Agent::Codex => AgentKind::Codex,
        Agent::Gemini => AgentKind::Gemini,
        Agent::Kimi => AgentKind::Kimi,
    }
}

fn file() -> PathBuf {
    marspot_term::paths::state_root().join(FILE)
}

fn table() -> MutexGuard<'static, Option<Table>> {
    TABLE.lock().unwrap_or_else(|p| p.into_inner())
}

/// Run `f` on the table, which returns the pane to keep when it changed
/// a row; in memory when the table is loaded and no change waits for
/// the load, else after the changes before it, where a read may block.
/// The write goes off the main thread.
fn apply(f: impl FnOnce(&mut Table) -> Option<u64> + Send + 'static) {
    let path = file();
    let p = io::pending();
    if !p.loading {
        let mut t = table();
        if let Some(table) = t.as_mut().filter(|t| t.path == path) {
            let keep = f(table);
            drop(t);
            drop(p);
            if let Some(keep) = keep {
                io::off_main(move || io::persist(keep));
            }
            return;
        }
    }
    io::queue(p, Box::new(f));
}

/// `f` on the table if it is in memory with no change waiting for the
/// load; never waits on a disk.
fn now<T>(f: impl FnOnce(&mut Table) -> T) -> Option<T> {
    let path = file();
    let p = io::pending();
    if p.loading {
        return None;
    }
    let mut t = table();
    t.as_mut().filter(|t| t.path == path).map(f)
}

/// Pane `sid`'s flags for `agent` if the table is in memory and up to
/// date; None while it is not known yet.
pub(crate) fn of_now(sid: u64, agent: Agent) -> Option<Vec<String>> {
    now(|t| t.rows.iter().find(|r| r.sid == sid && r.agent == agent).map(|r| r.words.clone()).unwrap_or_default())
}

/// Remember that marspot is starting pane `sid`'s `agent` with `words`,
/// leaving out `left` of its row for files that are gone (None: not
/// known, the row's own stands); true when the row changed.  A pane opened again for kept pane `from` that has
/// no row of its own yet takes `from`'s as given.
pub(super) fn started(t: &mut Table, from: u64, sid: u64, agent: Agent, words: Vec<String>, left: Option<Vec<String>>) -> bool {
    let mut changed = false;
    if from != sid
        && !t.rows.iter().any(|r| r.sid == sid && r.agent == agent)
        && let Some(old) = t.rows.iter().find(|r| r.sid == from && r.agent == agent)
    {
        let old = old.words.clone();
        changed |= put(&mut t.rows, sid, agent, Source::Given, old);
    }
    if let Some(left) = left
        && let Some(r) = t.rows.iter_mut().find(|r| r.sid == sid && r.agent == agent)
        && r.left_out != left
    {
        r.left_out = left;
        changed = true;
    }
    if t.started.len() >= ROWS_CAP {
        t.started.clear();
    }
    t.started.insert((sid, agent.key()), words);
    changed
}

/// Put `words` in as pane `sid`'s row for `agent`; none takes it away.
/// True when anything changed.
pub(crate) fn put(rows: &mut Vec<Row>, sid: u64, agent: Agent, source: Source, words: Vec<String>) -> bool {
    let at = rows.iter().position(|r| r.sid == sid && r.agent == agent);
    let words = match at {
        Some(i) if rows[i].source == Source::Given && source == Source::Seen && mode::split(&words).0.is_empty() => {
            let kept = mode::over_given(&rows[i].words, &words);
            if !kept.is_empty() {
                return std::mem::replace(&mut rows[i].words, kept) != rows[i].words;
            }
            kept
        }
        _ => words,
    };
    match (at, words.is_empty()) {
        (Some(i), true) => {
            rows.remove(i);
            true
        }
        (Some(i), false) if rows[i].words == words && rows[i].source == source => false,
        (Some(i), false) => {
            rows[i] = Row { sid, agent, source, words, left_out: Vec::new() };
            true
        }
        (None, true) => false,
        (None, false) => {
            rows.push(Row { sid, agent, source, words, left_out: Vec::new() });
            true
        }
    }
}

/// `words` read off the argv of a new agent process in pane `sid`: the
/// one marspot started, with what it gave it or with the row less what
/// its latest start left out, leaves the row alone.
pub(crate) fn seen(t: &mut Table, sid: u64, agent: Agent, words: Vec<String>) -> bool {
    let ours = t.started.remove(&(sid, agent.key())).is_some_and(|s| s == words);
    if let Some(r) = t.rows.iter().find(|r| r.sid == sid && r.agent == agent)
        && (ours || (!r.left_out.is_empty() && minus(&r.words, &r.left_out) == words))
    {
        return false;
    }
    put(&mut t.rows, sid, agent, Source::Seen, words)
}

/// The flags given for pane `sid`'s `agent` over the control socket,
/// already checked by `allow::carried_given`; none takes them away.
/// The mode the latest argv named stays.
pub(crate) fn give(sid: u64, agent: Agent, words: Vec<String>) {
    apply(move |t| {
        let perm = t.rows.iter().find(|r| r.sid == sid && r.agent == agent).map(|r| mode::split(&r.words).1).unwrap_or_default();
        put(&mut t.rows, sid, agent, Source::Given, mode::with(words, perm)).then_some(sid)
    });
}

/// A pane opened again as `to` for the kept pane `from`: its flags go
/// with it.
pub(crate) fn moved(from: u64, to: u64) {
    apply(move |t| {
        let mine: Vec<Row> = t.rows.iter().filter(|r| r.sid == from).cloned().collect();
        let mut changed = false;
        for r in mine {
            changed |= put(&mut t.rows, to, r.agent, r.source, r.words);
        }
        changed.then_some(to)
    });
}

/// Read the flags of every pane's `agent` (`front`: the pane's agent
/// process, as its plugin binds it) off its argv, once per process
/// image.
/// Allocates nothing while no pane has a new one.
pub(crate) fn note<'a>(obs: &'a Observation, agent: Agent, front: impl Fn(&'a Session) -> Option<&'a Proc>) {
    let mut new: Option<Vec<(u64, Vec<String>)>> = None;
    {
        let mut read = READ_FROM.lock().unwrap_or_else(|p| p.into_inner());
        let read = read.get_or_insert_with(HashMap::new);
        for s in obs.live() {
            let Some(p) = front(s) else { continue };
            let Some(argv) = p.argv.as_ref() else { continue };
            if !fresh(read, (s.entry.id, agent.key()), p.row.id(), argv) {
                continue;
            }
            // a codex profile is read under the home this codex ran under
            let home = || (agent == Agent::Codex).then(|| mode::codex_home(marspot_proc::proc_env_values(p.row.pid, &["CODEX_HOME"]))).flatten();
            new.get_or_insert_with(Vec::new).push((s.entry.id, mode::own_dropped_in(agent, argv.get(1..).unwrap_or_default(), &home)));
        }
    }
    let Some(new) = new else { return };
    apply(move |t| {
        let mut changed = None;
        for (sid, words) in new {
            if seen(t, sid, agent, words) {
                changed = Some(sid);
            }
        }
        changed
    });
}

#[cfg(test)]
#[path = "launch_flags_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "launch_carry_tests.rs"]
mod carry_tests;
#[cfg(test)]
#[path = "launch_partial_tests.rs"]
mod partial_tests;
