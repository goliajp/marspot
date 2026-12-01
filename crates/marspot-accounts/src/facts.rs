//! Placements and refusals, appended per agent and per day (UTC):
//! `facts/<agent>-<yyyy-mm-dd>.log`, one JSON object a line.
//!
//! A day's file takes lines of both kinds up to `PLAN_CAP`; past it
//! only facts, up to `FACT_CAP`; past that nothing more that day.  A
//! day's file older than `KEEP_DAYS` is removed when the next day's
//! file is started.  Lines are only ever appended.

use std::io::{self, Write as _};

use marspot_json::{Value, obj};

use crate::{Agent, Dir};

pub const PLAN_CAP: u64 = 1024 * 1024;
pub const FACT_CAP: u64 = 4 * 1024 * 1024;
pub const KEEP_DAYS: i64 = 15;

/// How much a line matters once the day's file is large.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Weight {
    /// What a pick weighed and found nowhere for: dropped first.
    Plan,
    /// What happened: a placement, a move, a refusal.
    Fact,
}

/// One line.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub at: i64,
    /// `placed`, `moved`, `released`, `refused`, `no_account`, …
    pub kind: String,
    pub holder: String,
    pub profile: Option<u8>,
    pub model: Option<String>,
    pub session: u64,
    pub detail: String,
}

impl Line {
    pub fn to_json(&self) -> String {
        let mut v = obj([
            ("at", Value::from(self.at)),
            ("kind", Value::from(self.kind.as_str())),
            ("holder", Value::from(self.holder.as_str())),
            ("session", Value::Num(self.session as f64)),
        ]);
        if let Some(p) = self.profile {
            v.set("profile", Value::from(i64::from(p)));
        }
        if let Some(m) = &self.model {
            v.set("model", Value::from(m.as_str()));
        }
        if !self.detail.is_empty() {
            v.set("detail", Value::from(self.detail.as_str()));
        }
        v.to_json()
    }
}

/// `yyyy-mm-dd` of unix second `at`, UTC.
pub fn day(at: i64) -> String {
    let (y, m, d) = crate::live::civil_from_days(at.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// Append `line` to `agent`'s file of its day, under the day's caps.
/// Returns whether it was written.
pub fn append(dir: &Dir, agent: Agent, weight: Weight, line: &Line) -> io::Result<bool> {
    let path = dir.facts().join(format!("{}-{}.log", agent.word(), day(line.at)));
    let size = match std::fs::metadata(&path) {
        Ok(m) => Some(m.len()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let cap = match weight {
        Weight::Plan => PLAN_CAP,
        Weight::Fact => FACT_CAP,
    };
    if size.unwrap_or(0) >= cap {
        return Ok(false);
    }
    if size.is_none() {
        prune(dir, line.at)?;
    }
    let mut text = line.to_json();
    text.push('\n');
    let mut f = crate::dir::file_options().create(true).append(true).open(&path)?;
    crate::dir::tighten_file(&f)?;
    f.write_all(text.as_bytes())?;
    Ok(true)
}

/// Remove the day files older than `KEEP_DAYS` before `now`.
fn prune(dir: &Dir, now: i64) -> io::Result<()> {
    let oldest = day(now - KEEP_DAYS * 86_400);
    let entries = match std::fs::read_dir(dir.facts()) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        r => r?,
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(stem) = name.strip_suffix(".log") else { continue };
        // the day is the name's last ten characters
        let Some(d) = stem.get(stem.len().saturating_sub(10)..) else { continue };
        if d.len() == 10 && d.as_bytes()[4] == b'-' && d < oldest.as_str() {
            std::fs::remove_file(e.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "facts_tests.rs"]
mod tests;
