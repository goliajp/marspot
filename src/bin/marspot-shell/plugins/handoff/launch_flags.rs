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
//! wrapper may start the agent without them showing.
//!
//! The file `pane-flags.tsv` in the state root, one row per pane and
//! agent: `sid<TAB>agent<TAB>given|seen<TAB>flag<TAB>value...`, the
//! words verbatim.  Only the shell writes it, whole; a line that does
//! not read is skipped.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use marspot::pidtree::ProcId;
use marspot_peer::control::AgentKind;

use super::launch_line;
use super::transcript::Agent;
use crate::observe::{Observation, Proc, Session};
use crate::plugins::helpers::allow;
use crate::plugins::pty_op::PtyCommand;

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

struct Table {
    path: PathBuf,
    rows: Vec<Row>,
    /// The agent process each pane's row was last read from, so an
    /// argv is parsed once per process.
    read_from: HashMap<(u64, &'static str), ProcId>,
}

static TABLE: Mutex<Option<Table>> = Mutex::new(None);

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

pub(crate) fn encode(rows: &[Row]) -> String {
    let mut s = String::new();
    for r in rows {
        let source = if r.source == Source::Given { "given" } else { "seen" };
        s.push_str(&format!("{}\t{}\t{source}", r.sid, r.agent.key()));
        for w in &r.words {
            s.push('\t');
            s.push_str(w);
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
        let words: Vec<String> = f[3..].iter().map(|w| w.to_string()).collect();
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

fn with<T>(f: impl FnOnce(&mut Table) -> T) -> T {
    let path = file();
    let mut t = TABLE.lock().unwrap_or_else(|p| p.into_inner());
    if t.as_ref().is_none_or(|t| t.path != path) {
        let rows = decode(&std::fs::read_to_string(&path).unwrap_or_default());
        *t = Some(Table { path, rows, read_from: HashMap::new() });
    }
    f(t.as_mut().expect("loaded above"))
}

/// Write the rows, those of panes that are gone dropped first; `keep`:
/// a pane whose session directory may not be there yet.
fn persist(t: &mut Table, keep: u64) {
    if let Some(dir) = t.path.parent() {
        let mut live = marspot_term::session_registry::list_session_dir_ids();
        // a kept pane that is gone is opened again with its flags
        live.extend(marspot_term::kept_panes::read().into_iter().filter_map(|k| k.sid));
        t.rows.retain(|r| r.sid == keep || live.contains(&r.sid));
        let over = t.rows.len().saturating_sub(ROWS_CAP);
        t.rows.drain(..over);
        let tmp = t.path.with_extension("tmp");
        let written = std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&tmp, encode(&t.rows))).and_then(|()| std::fs::rename(&tmp, &t.path));
        if let Err(e) = written {
            marspot::lx_warn!("launch_flags.not_written", &format!("{}: {e}", t.path.display()));
        }
    }
}

/// Put `words` in as pane `sid`'s row for `agent`; none takes it away.
/// True when anything changed.
fn put(rows: &mut Vec<Row>, sid: u64, agent: Agent, source: Source, words: Vec<String>) -> bool {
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

/// The flags pane `sid` keeps for `agent`.
pub(crate) fn of(sid: u64, agent: Agent) -> Vec<String> {
    with(|t| t.rows.iter().find(|r| r.sid == sid && r.agent == agent).map(|r| r.words.clone()).unwrap_or_default())
}

/// The flags given for pane `sid`'s `agent` over the control socket,
/// already checked by `allow::carried_given`; none takes them away.
pub(crate) fn give(sid: u64, agent: Agent, words: Vec<String>) {
    with(|t| {
        if put(&mut t.rows, sid, agent, Source::Given, words) {
            persist(t, sid);
        }
    });
}

/// A pane opened again as `to` for the kept pane `from`: its flags go
/// with it.
pub(crate) fn moved(from: u64, to: u64) {
    with(|t| {
        let mine: Vec<Row> = t.rows.iter().filter(|r| r.sid == from).map(|r| Row { sid: to, ..r.clone() }).collect();
        let mut changed = false;
        for r in mine {
            changed |= put(&mut t.rows, to, r.agent, r.source, r.words);
        }
        if changed {
            persist(t, to);
        }
    });
}

/// Read the flags of every pane's `agent` (`front`: the pane's agent
/// process, as its plugin binds it) off its argv, once per process.
pub(crate) fn note<'a>(obs: &'a Observation, agent: Agent, front: impl Fn(&'a Session) -> Option<&'a Proc>) {
    let mut seen: Vec<(u64, ProcId, &'a [String])> = Vec::new();
    for s in obs.live() {
        if let Some(argv) = front(s).and_then(|p| Some((p.row.id(), p.argv.as_deref()?))) {
            seen.push((s.entry.id, argv.0, argv.1));
        }
    }
    if seen.is_empty() {
        return;
    }
    with(|t| {
        let mut changed = None;
        for (sid, proc, argv) in seen {
            if t.read_from.insert((sid, agent.key()), proc) == Some(proc) {
                continue;
            }
            if put(&mut t.rows, sid, agent, Source::Seen, own_dropped(agent, argv.get(1..).unwrap_or_default())) {
                changed = Some(sid);
            }
        }
        if t.read_from.len() > ROWS_CAP {
            t.read_from.clear();
        }
        if let Some(sid) = changed {
            persist(t, sid);
        }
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

/// The flags to start pane `sid`'s `agent` with, run in `cwd`: a flag
/// naming a file that is not there is left out of this start with a
/// warning, and stays on record.
pub(crate) fn for_start(sid: Option<u64>, agent: Agent, cwd: Option<&str>) -> Vec<String> {
    let Some(sid) = sid else { return Vec::new() };
    present(sid, &of(sid, agent), cwd)
}

/// As [`for_start`], for the pane whose shell is `shell_pid`, as the
/// observer last saw it.
pub(crate) fn for_shell(shell_pid: i32, agent: Agent, cwd: Option<&str>) -> Vec<String> {
    if with(|t| t.rows.iter().all(|r| r.agent != agent)) {
        return Vec::new();
    }
    let obs = crate::observe::shared().latest();
    let sid = obs.sessions.iter().find(|s| s.shell.is_some_and(|p| p.pid == shell_pid)).map(|s| s.entry.id);
    for_start(sid, agent, cwd)
}

pub(crate) fn present(sid: u64, words: &[String], cwd: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    for pair in words.chunks(2) {
        let [flag, value] = pair else { continue };
        let is_file = matches!(flag.as_str(), "--append-system-prompt-file" | "--system-prompt-file") || (flag == "--mcp-config" && !value.trim_start().starts_with('{'));
        let path = match (Path::new(value).is_absolute(), cwd) {
            (true, _) => Some(PathBuf::from(value)),
            (false, Some(d)) => Some(Path::new(d).join(value)),
            (false, None) => None,
        };
        if is_file && path.is_some_and(|p| !p.exists()) {
            marspot::lx_warn!("launch_flags.file_missing", &format!("pane {sid}: {flag} {value} is not there; started without it"));
            continue;
        }
        out.extend([flag.clone(), value.clone()]);
    }
    out
}

/// `cmd` with the flags of [`for_shell`] after it.
pub(crate) fn add_for_shell(cmd: PtyCommand, shell_pid: i32, agent: Agent, cwd: Option<&str>) -> PtyCommand {
    append(cmd, &for_shell(shell_pid, agent, cwd))
}

/// `cmd` with `words` after it, each one word.
pub(crate) fn append(cmd: PtyCommand, words: &[String]) -> PtyCommand {
    words.iter().fold(cmd, |c, w| launch_line::word(c, w))
}

#[cfg(test)]
#[path = "launch_flags_tests.rs"]
mod tests;
