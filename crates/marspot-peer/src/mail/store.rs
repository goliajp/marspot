//! How much of the record is kept.
//!
//! A day's record file and its bodies go together, oldest day first,
//! when the day is older than [`Retention::days`] or the record is over
//! one of its byte caps.  A day is never removed while a message
//! accepted on it is still open, nor the day being written: every open
//! message has a limit that closes it within [`READ_LIMIT`] plus the
//! two hand-over limits, well inside the days kept, so this holds
//! nothing back for long.  Once only such days are left over a cap, new
//! messages are refused until a day can go.
//!
//! [`READ_LIMIT`]: super::machine::READ_LIMIT

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::Path;

use super::event::{Ms, day_of};
use super::log::{Log, days_in};
use super::machine::Mail;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Retention {
    pub days: i64,
    /// All record files together.
    pub log_cap: u64,
    /// All bodies together.
    pub body_cap: u64,
}

pub const RETENTION: Retention = Retention { days: 15, log_cap: 64 << 20, body_cap: 256 << 20 };

/// Bytes on disk per day: record file, bodies.
#[derive(Debug, Default)]
pub struct Sizes(BTreeMap<String, (u64, u64)>);

impl Sizes {
    pub(super) fn scan(dir: &Path, days: &[String]) -> io::Result<Sizes> {
        let mut s = Sizes::default();
        for d in days {
            let log = fs::metadata(dir.join(format!("{d}.log")))?.len();
            s.0.insert(d.clone(), (log, 0));
        }
        if let Ok(rd) = fs::read_dir(dir.join("bodies")) {
            for e in rd.flatten() {
                let Ok(day) = e.file_name().into_string() else { continue };
                let total: u64 = fs::read_dir(e.path())?.flatten().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum();
                s.0.entry(day).or_default().1 += total;
            }
        }
        Ok(s)
    }
    pub(super) fn ensure(&mut self, day: &str) {
        self.0.entry(day.to_string()).or_default();
    }
    pub(super) fn add_log(&mut self, day: &str, n: u64) {
        self.0.entry(day.to_string()).or_default().0 += n;
    }
    pub(super) fn add_body(&mut self, day: &str, n: u64) {
        self.0.entry(day.to_string()).or_default().1 += n;
    }
    pub fn log_total(&self) -> u64 {
        self.0.values().map(|v| v.0).sum()
    }
    pub fn body_total(&self) -> u64 {
        self.0.values().map(|v| v.1).sum()
    }
}

impl Log {
    /// Remove whole days, oldest first, while one is past the days kept
    /// or the record is over a cap (with `need` more bytes of bodies to
    /// come); returns the days removed.  The
    /// snapshot is written again afterwards, as it may point into a
    /// removed file.
    pub fn prune(&mut self, mail: &Mail, now: Ms, need: u64) -> io::Result<Vec<String>> {
        let oldest_open = mail.open.values().map(|m| day_of(m.accepted_at)).min();
        let too_old = day_of(now - (self.retention.days - 1) * 86_400_000);
        let mut days: Vec<String> = self.sizes.0.keys().cloned().collect();
        days.extend(days_in(&self.dir)?);
        days.sort();
        days.dedup();
        let mut removed = Vec::new();
        for day in days {
            let over = self.sizes.log_total() > self.retention.log_cap || self.sizes.body_total() + need > self.retention.body_cap;
            if !(day < too_old || over) {
                break;
            }
            if oldest_open.as_ref().is_some_and(|o| day >= *o) || day == self.current_day() {
                break;
            }
            let _ = fs::remove_file(self.dir.join(format!("{day}.log")));
            let _ = fs::remove_dir_all(self.dir.join("bodies").join(&day));
            self.sizes.0.remove(&day);
            removed.push(day);
        }
        if !removed.is_empty() {
            self.snapshot(mail)?;
        }
        Ok(removed)
    }

    /// Why a message of `len` bytes cannot be taken now, if it cannot:
    /// the record is over a cap and nothing more can go.
    pub fn full(&mut self, mail: &Mail, now: Ms, len: u64) -> io::Result<Option<String>> {
        let over = |l: &Log| l.sizes.log_total() > l.retention.log_cap || l.sizes.body_total() + len > l.retention.body_cap;
        if !over(self) {
            return Ok(None);
        }
        self.prune(mail, now, len)?;
        Ok(over(self).then(|| "the message store is full; older messages are still open".to_string()))
    }

    /// Prune when a cap was crossed by the last append.
    pub fn over_cap(&self) -> bool {
        self.sizes.log_total() > self.retention.log_cap || self.sizes.body_total() > self.retention.body_cap
    }
}
