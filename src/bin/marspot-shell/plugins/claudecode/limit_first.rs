//! When a look first found each pane's usage-limit panel, kept in
//! `limit_panels.tsv` so a shell restart (every silent update is one)
//! reads a panel left up against when it came up, not against the first
//! look of the new shell.  One row per pane with a panel up, dropped
//! with the panel or the pane; a row lasts as long as its panel, since
//! a panel left up two days is still judged by its first sighting.
//!
//! Between two looks claude may finish a turn, be refused again and
//! draw a panel of the same words.  The transcript tells the two apart:
//! a turn writes a prompt or a reply (a refusal is a reply), while a
//! command such as `/model` writes neither, so a row keeps the newest
//! such record at its sighting and a newer one makes the panel new.
//! Those records go to `limit_turns.tsv` beside it, so a shell rolled
//! back to one that knows no turns still reads its panels unchanged.

use std::path::PathBuf;

use marspot_adapters::claude::text::{top_level_str, unix_of_iso};
use marspot_proc::ProcId;
use marspot_term::id_hash::IdMap;

use crate::plugins::LogLevel;

/// The file in the plugin's state directory.
pub(in crate::plugins::claudecode) const PANELS_FILE: &str = "limit_panels.tsv";
const HEADER: &str = "limit_panels\t1";
/// The turn kept for each row, beside the panels file.
pub(in crate::plugins::claudecode) const TURNS_FILE: &str = "limit_turns.tsv";
const TURNS_HEADER: &str = "limit_turns\t1";
/// More rows than panes can ever be open is not a file this wrote.
const MAX_ROWS: usize = 512;
/// How many records back from a transcript's end a turn is looked for.
const MAX_BACK: usize = 256;

/// A pane's panel: the claude that showed it and the reset it words.
pub(in crate::plugins::claudecode) type PanelKey = (ProcId, Option<String>);

/// The newest record of a turn in a transcript: its uuid, and when it
/// was written in unix seconds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::plugins::claudecode) struct Turn {
    pub uuid: String,
    pub at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::plugins::claudecode) struct Row {
    pub key: PanelKey,
    pub first: i64,
    /// The uuid of the newest turn record when the panel was first seen;
    /// None when none was read then, or the row is from a shell that
    /// kept none.
    pub turn: Option<String>,
}

#[derive(Debug, Default)]
pub(in crate::plugins::claudecode) struct FirstSeen {
    rows: IdMap<u64, Row>,
    file: Option<PathBuf>,
    changed: bool,
}

impl FirstSeen {
    pub(in crate::plugins::claudecode) fn at(file: PathBuf) -> Self {
        FirstSeen { file: Some(file), ..Default::default() }
    }

    /// Read back what an earlier shell wrote; a file of another shape,
    /// or none, starts empty.
    pub(in crate::plugins::claudecode) fn load(&mut self) {
        let Some(file) = self.file.as_ref() else { return };
        let Ok(text) = std::fs::read_to_string(file) else { return };
        self.rows = decode(&text).unwrap_or_default();
        // turns of rows no longer there, or a file of another shape, are dropped
        let turns = std::fs::read_to_string(file.with_file_name(TURNS_FILE)).ok();
        for (sid, uuid) in turns.as_deref().and_then(decode_turns).unwrap_or_default() {
            if let Some(row) = self.rows.get_mut(&sid) {
                row.turn = Some(uuid);
            }
        }
    }

    /// When pane `sid`'s panel `key` was first found: the time kept for
    /// it, else `now`, kept from here on.  `turn` is the transcript's
    /// newest turn record now; one written after the panel kept was
    /// first seen makes this panel a new one.
    pub(in crate::plugins::claudecode) fn first(&mut self, sid: u64, key: PanelKey, now: i64, turn: Option<Turn>) -> i64 {
        if let Some(row) = self.rows.get_mut(&sid).filter(|r| r.key == key) {
            match turn.as_ref() {
                Some(t) if is_newer(row, t) => {}
                Some(t) if row.turn.is_none() => {
                    row.turn = Some(t.uuid.clone());
                    self.changed = true;
                    return row.first;
                }
                _ => return row.first,
            }
        }
        self.rows.insert(sid, Row { key, first: now, turn: turn.map(|t| t.uuid) });
        self.changed = true;
        now
    }

    pub(in crate::plugins::claudecode) fn forget(&mut self, sid: u64) {
        self.changed |= self.rows.remove(&sid).is_some();
    }

    /// Keep the rows of live panes, and write the file when it changed.
    pub(in crate::plugins::claudecode) fn retain(&mut self, live: impl Fn(u64) -> bool, log: &mut Vec<(LogLevel, &'static str, String)>) {
        let before = self.rows.len();
        self.rows.retain(|sid, _| live(*sid));
        self.changed |= self.rows.len() != before;
        let Some(file) = self.file.as_ref().filter(|_| self.changed) else { return };
        self.changed = false;
        // read back by the next shell: never let it see half of one
        let turns = file.with_file_name(TURNS_FILE);
        for (path, text) in [(file.as_path(), encode(&self.rows)), (turns.as_path(), encode_turns(&self.rows))] {
            if let Err(e) = crate::plugins::handoff::write_atomic(path, text.as_bytes()) {
                log.push((LogLevel::Warn, "limit_panel.persist_failed", format!("{e}")));
            }
        }
    }
}

/// Whether `t` is a turn written after `row`'s panel was first seen.
/// Another record than the one kept is newer unless written before the
/// sighting (a transcript resumed from an older session).  With none
/// kept, only one written in a later second counts: the refusal behind
/// the panel itself is written before the sighting, maybe the same
/// second.
fn is_newer(row: &Row, t: &Turn) -> bool {
    match row.turn.as_deref() {
        Some(kept) => kept != t.uuid && t.at >= row.first,
        None => t.at > row.first,
    }
}

/// The newest record of a turn in a transcript's tail window: claude's
/// reply, its refusal among them, or a prompt (a user record with an
/// `origin`).  Not a tool's result, which comes after a reply, nor the
/// user records a command such as `/model` writes, nor a subagent's.
pub(in crate::plugins::claudecode) fn last_turn(tail: &str) -> Option<Turn> {
    let line = tail.lines().rev().filter(|l| !l.trim().is_empty()).take(MAX_BACK).find(|l| {
        !l.contains(r#""isSidechain":true"#)
            && match top_level_str(l, "type") {
                Some("assistant") => true,
                Some("user") => l.contains(r#""origin":{"#),
                _ => false,
            }
    })?;
    let uuid = top_level_str(line, "uuid")?.to_string();
    Some(Turn { uuid, at: unix_of_iso(top_level_str(line, "timestamp")?)? })
}

/// `sid pid start_us first [reset]`, tab-separated, sorted by pane.
fn encode(rows: &IdMap<u64, Row>) -> String {
    let mut out = format!("{HEADER}\n");
    for (sid, Row { key: (claude, reset), first, .. }) in sorted(rows) {
        out.push_str(&format!("{sid}\t{}\t{}\t{first}", claude.pid, claude.start_us));
        if let Some(r) = reset {
            out.push_str(&format!("\t{r}"));
        }
        out.push('\n');
    }
    out
}

/// `sid uuid` for the rows that keep a turn, sorted by pane.
fn encode_turns(rows: &IdMap<u64, Row>) -> String {
    let mut out = format!("{TURNS_HEADER}\n");
    for (sid, row) in sorted(rows) {
        if let Some(t) = &row.turn {
            out.push_str(&format!("{sid}\t{t}\n"));
        }
    }
    out
}

fn sorted(rows: &IdMap<u64, Row>) -> Vec<(u64, &Row)> {
    let mut v: Vec<(u64, &Row)> = rows.iter().map(|(s, r)| (*s, r)).collect();
    v.sort_unstable_by_key(|(s, _)| *s);
    v
}

/// The rows of a file [`encode`] wrote, without their turns; None for
/// anything else.
pub(in crate::plugins::claudecode) fn decode(text: &str) -> Option<IdMap<u64, Row>> {
    let mut lines = text.lines();
    if lines.next()? != HEADER {
        return None;
    }
    let mut rows = IdMap::default();
    for line in lines {
        let f: Vec<&str> = line.split('\t').collect();
        let (sid, pid, start_us, first, reset) = match f.as_slice() {
            [s, p, u, t] => (s, p, u, t, None),
            // an empty reset is a panel naming no time, kept as worded
            [s, p, u, t, r] => (s, p, u, t, Some(r.to_string())),
            _ => return None,
        };
        let claude = ProcId { pid: pid.parse().ok()?, start_us: start_us.parse().ok()? };
        rows.insert(sid.parse().ok()?, Row { key: (claude, reset), first: first.parse().ok()?, turn: None });
        if rows.len() > MAX_ROWS {
            return None;
        }
    }
    Some(rows)
}

/// The turns of a file [`encode_turns`] wrote; None for anything else.
pub(in crate::plugins::claudecode) fn decode_turns(text: &str) -> Option<Vec<(u64, String)>> {
    let mut lines = text.lines();
    if lines.next()? != TURNS_HEADER {
        return None;
    }
    let mut turns = Vec::new();
    for line in lines {
        let (sid, uuid) = line.split_once('\t')?;
        if uuid.is_empty() || uuid.contains('\t') || turns.len() >= MAX_ROWS {
            return None;
        }
        turns.push((sid.parse().ok()?, uuid.to_string()));
    }
    Some(turns)
}
