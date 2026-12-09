//! When a look first found each pane's usage-limit panel, kept in
//! `limit_panels.tsv` so a shell restart (every silent update is one)
//! reads a panel left up against when it came up, not against the first
//! look of the new shell.  One row per pane with a panel up, dropped
//! with the panel or the pane; a row lasts as long as its panel, since
//! a panel left up two days is still judged by its first sighting.

use std::path::PathBuf;

use marspot_proc::ProcId;
use marspot_term::id_hash::IdMap;

use crate::plugins::LogLevel;

/// The file in the plugin's state directory.
pub(in crate::plugins::claudecode) const PANELS_FILE: &str = "limit_panels.tsv";
const HEADER: &str = "limit_panels\t1";
/// More rows than panes can ever be open is not a file this wrote.
const MAX_ROWS: usize = 512;

/// A pane's panel: the claude that showed it and the reset it words.
pub(in crate::plugins::claudecode) type PanelKey = (ProcId, Option<String>);

#[derive(Debug, Default)]
pub(in crate::plugins::claudecode) struct FirstSeen {
    rows: IdMap<u64, (PanelKey, i64)>,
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
        if let Some(text) = self.file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()) {
            self.rows = decode(&text).unwrap_or_default();
        }
    }

    /// When pane `sid`'s panel `key` was first found: the time kept for
    /// it, else `now`, kept from here on.
    pub(in crate::plugins::claudecode) fn first(&mut self, sid: u64, key: PanelKey, now: i64) -> i64 {
        match self.rows.get(&sid) {
            Some((k, t)) if *k == key => *t,
            _ => {
                self.rows.insert(sid, (key, now));
                self.changed = true;
                now
            }
        }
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
        if let Err(e) = crate::plugins::handoff::write_atomic(file, encode(&self.rows).as_bytes()) {
            log.push((LogLevel::Warn, "limit_panel.persist_failed", format!("{e}")));
        }
    }
}

/// `sid pid start_us first [reset]`, tab-separated, sorted by pane.
fn encode(rows: &IdMap<u64, (PanelKey, i64)>) -> String {
    let mut sids: Vec<u64> = rows.keys().copied().collect();
    sids.sort_unstable();
    let mut out = format!("{HEADER}\n");
    for sid in sids {
        let ((claude, reset), first) = &rows[&sid];
        out.push_str(&format!("{sid}\t{}\t{}\t{first}", claude.pid, claude.start_us));
        if let Some(r) = reset {
            out.push_str(&format!("\t{r}"));
        }
        out.push('\n');
    }
    out
}

/// The rows of a file [`encode`] wrote; None for anything else.
pub(in crate::plugins::claudecode) fn decode(text: &str) -> Option<IdMap<u64, (PanelKey, i64)>> {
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
        rows.insert(sid.parse().ok()?, ((claude, reset), first.parse().ok()?));
        if rows.len() > MAX_ROWS {
            return None;
        }
    }
    Some(rows)
}

