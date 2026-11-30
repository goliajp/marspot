//! The extra flags a pane's agent runs with (a system prompt file, an
//! MCP config, another directory) that marspot passes again whenever it
//! starts that agent in the same pane itself: an account switch, a
//! move between agents, a restore after a restart, a kept pane opened
//! again.  Only the flags `allow::carried` lists, never one that
//! touches permission.
//!
//! Kept per pane and agent, not per directory, so a helper started in
//! the same directory does not take them on.  A row is `seen` when it
//! was read from the argv of the agent running in the pane, `given`
//! when it came over the control socket (`pane.keep`, `pane.open`); a
//! seen argv with none of the flags does not wipe a given row, since a
//! wrapper may start the agent without them showing, and an agent that
//! marspot started with fewer flags than the row holds (a file that was
//! gone) leaves the row as it is.
//!
//! The file `pane-flags.tsv` in the state root, one row per pane and
//! agent: `sid<TAB>agent<TAB>given|seen<TAB>flag<TAB>value...`, each
//! word with `\`, tab, newline and return escaped.  Only the shell
//! writes it, whole; a line that does not read is skipped.  The main
//! thread never reads or writes it (`launch_flags_io.rs`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use marspot::pidtree::ProcId;
use marspot_peer::control::AgentKind;

use super::transcript::Agent;
use crate::observe::{Observation, Proc, Session};
use crate::plugins::helpers::allow;

#[path = "launch_flags_io.rs"]
mod io;
pub(crate) use io::of;
#[path = "launch_carry.rs"]
mod carry;
pub(crate) use carry::{for_pane, for_start};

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
}

pub(crate) struct Table {
    path: PathBuf,
    rows: Vec<Row>,
    /// The flags marspot's own latest start of each pane's agent was
    /// given, until the observer sees the process it started.
    started: HashMap<(u64, &'static str), Vec<String>>,
}

static TABLE: Mutex<Option<Table>> = Mutex::new(None);

/// The agent process each pane's argv was last read from, so an argv
/// is read once per process; only the observing tick touches it.
static READ_FROM: Mutex<Option<HashMap<(u64, &'static str), ProcId>>> = Mutex::new(None);

pub(crate) fn kind(a: Agent) -> AgentKind {
    match a {
        Agent::Claude => AgentKind::Claude,
        Agent::Codex => AgentKind::Codex,
        Agent::Gemini => AgentKind::Gemini,
        Agent::Kimi => AgentKind::Kimi,
    }
}

fn agent_of(key: &str) -> Option<Agent> {
    [Agent::Claude, Agent::Codex, Agent::Gemini, Agent::Kimi].into_iter().find(|a| a.key() == key)
}

fn escape(w: &str) -> String {
    let mut s = String::with_capacity(w.len());
    for ch in w.chars() {
        match ch {
            '\\' => s.push_str("\\\\"),
            '\t' => s.push_str("\\t"),
            '\n' => s.push_str("\\n"),
            '\r' => s.push_str("\\r"),
            c => s.push(c),
        }
    }
    s
}

fn unescape(w: &str) -> String {
    let mut s = String::with_capacity(w.len());
    let mut it = w.chars();
    while let Some(ch) = it.next() {
        if ch != '\\' {
            s.push(ch);
            continue;
        }
        match it.next() {
            Some('t') => s.push('\t'),
            Some('n') => s.push('\n'),
            Some('r') => s.push('\r'),
            Some(c) => s.push(c),
            None => s.push('\\'),
        }
    }
    s
}

pub(crate) fn encode(rows: &[Row]) -> String {
    let mut s = String::new();
    for r in rows {
        let source = if r.source == Source::Given { "given" } else { "seen" };
        s.push_str(&format!("{}\t{}\t{source}", r.sid, r.agent.key()));
        for w in &r.words {
            s.push('\t');
            s.push_str(&escape(w));
        }
        s.push('\n');
    }
    s
}

/// The rows of `text`; of two rows for one pane and agent, the later.
pub(crate) fn decode(text: &str) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        let (Some(Ok(sid)), Some(agent), Some(source)) = (f.first().map(|s| s.parse::<u64>()), f.get(1).and_then(|a| agent_of(a)), f.get(2)) else {
            continue;
        };
        let source = match *source {
            "given" => Source::Given,
            "seen" => Source::Seen,
            _ => continue,
        };
        let words: Vec<String> = f[3..].iter().map(|w| unescape(w)).collect();
        // what reads back is only what would be kept from it now
        if words.is_empty() || allow::carried(kind(agent), &words) != words {
            continue;
        }
        rows.retain(|r| !(r.sid == sid && r.agent == agent));
        rows.push(Row { sid, agent, source, words });
    }
    let over = rows.len().saturating_sub(ROWS_CAP);
    rows.drain(..over);
    rows
}

fn file() -> PathBuf {
    marspot_term::paths::state_root().join(FILE)
}

fn table() -> MutexGuard<'static, Option<Table>> {
    TABLE.lock().unwrap_or_else(|p| p.into_inner())
}

/// Run `f` on the table, which returns the pane to keep when it changed
/// a row; in memory when the table is loaded, else where a read may
/// block.  The write goes off the main thread.
fn apply(f: impl FnOnce(&mut Table) -> Option<u64> + Send + 'static) {
    let path = file();
    let mut t = table();
    if let Some(table) = t.as_mut().filter(|t| t.path == path) {
        let keep = f(table);
        drop(t);
        if let Some(keep) = keep {
            io::off_main(move || io::persist(keep));
        }
        return;
    }
    drop(t);
    io::off_main(move || {
        if let Some(keep) = io::loaded(f) {
            io::persist(keep);
        }
    });
}

/// `f` on the table if it is in memory; never waits on a disk.
fn now<T>(f: impl FnOnce(&mut Table) -> T) -> Option<T> {
    let path = file();
    let mut t = table();
    t.as_mut().filter(|t| t.path == path).map(f)
}

/// Pane `sid`'s flags for `agent` if the table is in memory.
pub(crate) fn of_now(sid: u64, agent: Agent) -> Option<Vec<String>> {
    now(|t| t.rows.iter().find(|r| r.sid == sid && r.agent == agent).map(|r| r.words.clone()).unwrap_or_default())
}

/// Remember that marspot is starting pane `sid`'s `agent` with `words`.
pub(super) fn started(t: &mut Table, sid: u64, agent: Agent, words: Vec<String>) {
    if t.started.len() >= ROWS_CAP {
        t.started.clear();
    }
    t.started.insert((sid, agent.key()), words);
}

/// Put `words` in as pane `sid`'s row for `agent`; none takes it away.
/// True when anything changed.
pub(crate) fn put(rows: &mut Vec<Row>, sid: u64, agent: Agent, source: Source, words: Vec<String>) -> bool {
    let at = rows.iter().position(|r| r.sid == sid && r.agent == agent);
    match (at, words.is_empty()) {
        (Some(i), _) if rows[i].source == Source::Given && source == Source::Seen && words.is_empty() => false,
        (Some(i), true) => {
            rows.remove(i);
            true
        }
        (Some(i), false) if rows[i].words == words && rows[i].source == source => false,
        (Some(i), false) => {
            rows[i] = Row { sid, agent, source, words };
            true
        }
        (None, true) => false,
        (None, false) => {
            rows.push(Row { sid, agent, source, words });
            true
        }
    }
}

/// `words` read off the argv of a new agent process in pane `sid`: the
/// one marspot started with what it gave it leaves the row alone.
pub(crate) fn seen(t: &mut Table, sid: u64, agent: Agent, words: Vec<String>) -> bool {
    if t.started.remove(&(sid, agent.key())).is_some_and(|s| s == words) {
        return false;
    }
    put(&mut t.rows, sid, agent, Source::Seen, words)
}

/// The flags given for pane `sid`'s `agent` over the control socket,
/// already checked by `allow::carried_given`; none takes them away.
pub(crate) fn give(sid: u64, agent: Agent, words: Vec<String>) {
    apply(move |t| put(&mut t.rows, sid, agent, Source::Given, words).then_some(sid));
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
/// process, as its plugin binds it) off its argv, once per process.
/// Allocates nothing while no pane has a new one.
pub(crate) fn note<'a>(obs: &'a Observation, agent: Agent, front: impl Fn(&'a Session) -> Option<&'a Proc>) {
    let mut new: Option<Vec<(u64, Vec<String>)>> = None;
    {
        let mut read = READ_FROM.lock().unwrap_or_else(|p| p.into_inner());
        let read = read.get_or_insert_with(HashMap::new);
        for s in obs.live() {
            let Some(p) = front(s) else { continue };
            let Some(argv) = p.argv.as_deref() else { continue };
            let id = p.row.id();
            if read.get(&(s.entry.id, agent.key())) == Some(&id) {
                continue;
            }
            if read.len() >= ROWS_CAP {
                read.clear();
            }
            read.insert((s.entry.id, agent.key()), id);
            new.get_or_insert_with(Vec::new).push((s.entry.id, own_dropped(agent, argv.get(1..).unwrap_or_default())));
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

/// The carried flags of `words`, without the MCP config marspot gives
/// every claude it starts: that one is added again on its own.
pub(crate) fn own_dropped(agent: Agent, words: &[String]) -> Vec<String> {
    let mut kept = allow::carried(kind(agent), words);
    let own = marspot_term::paths::state_root().join("claude-mcp.json");
    let mut i = 0;
    while i + 1 < kept.len() {
        if kept[i] == "--mcp-config" && Path::new(&kept[i + 1]) == own {
            kept.drain(i..i + 2);
        } else {
            i += 2;
        }
    }
    kept
}

#[cfg(test)]
#[path = "launch_flags_tests.rs"]
mod tests;
#[cfg(test)]
#[path = "launch_carry_tests.rs"]
mod carry_tests;
