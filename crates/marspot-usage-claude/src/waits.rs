//! Until when each account's usage endpoint is not to be asked.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;
use std::time::Duration;

use marspot_json::{self as json, Value};

/// How long a store waits for another process's store: one holds the
/// lock for a read and a write of a small file.
const STORE_WAIT: Duration = Duration::from_secs(5);

/// Until when each account's usage endpoint is not to be called, by
/// address.  Kept in a file so a restart does not walk straight back
/// into a refusal.
#[derive(Debug, Default)]
pub struct Waits {
    all: BTreeMap<String, i64>,
    /// the waits this copy was told of since it was loaded, which
    /// [`Waits::store`] adds to what the file holds then
    told: BTreeMap<String, i64>,
    /// [`Waits::prune`] dropped a wait this copy was loaded with, which
    /// [`Waits::store`] then drops from the file too
    dropped: bool,
}

/// Equal when they hold the same waits.  Which of them were told and
/// whether any were pruned is not compared, though [`Waits::store`]
/// writes by those: compare [`Waits::to_json`] where only the waits
/// matter and the copies themselves where that is meant.
impl PartialEq for Waits {
    fn eq(&self, other: &Waits) -> bool {
        self.all == other.all
    }
}

impl Waits {
    pub fn parse(text: &str) -> Waits {
        let Ok(Value::Obj(kv)) = json::parse(text) else {
            return Waits::default();
        };
        let all = kv.into_iter().filter_map(|(email, until)| Some((email, until.i64()?))).collect();
        Waits { all, told: BTreeMap::new(), dropped: false }
    }

    /// The waits kept in `path`; none when it is missing or unreadable.
    pub fn load(path: &Path) -> Waits {
        Waits::parse(&std::fs::read_to_string(path).unwrap_or_default())
    }

    /// Add the waits this copy was told of to the ones in `path` now,
    /// drop those over at `now`, and write the file when that changes
    /// it.  Another process's pass may have written the file since this
    /// copy was loaded: its waits stay.  The read and the write are
    /// done under `<path>.lock`.
    pub fn store(&self, path: &Path, now: i64) -> std::io::Result<()> {
        // nothing to add and nothing this copy saw is over: leave the file
        if self.told.is_empty() && !self.dropped && self.all.values().all(|until| now < *until) {
            return Ok(());
        }
        let lock = path.with_extension("json.lock");
        let _held = marspot_accounts::FileLock::wait(&lock, STORE_WAIT).map_err(std::io::Error::other)?;
        let mut on_disk = Waits::load(path);
        let was = on_disk.to_json();
        for (email, until) in &self.told {
            let at = on_disk.all.entry(email.clone()).or_insert(*until);
            *at = (*at).max(*until);
        }
        on_disk.prune(now);
        if on_disk.to_json() == was {
            return Ok(());
        }
        on_disk.save(path)
    }

    /// Replace `path` with these waits, readable by this user only: it
    /// names the accounts.  Each process writes through its own
    /// temporary file, so two writers never mix one.
    fn save(&self, path: &Path) -> std::io::Result<()> {
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.write_all(self.to_json().as_bytes())?;
        drop(f);
        std::fs::rename(&tmp, path)
    }

    pub fn to_json(&self) -> String {
        Value::Obj(self.all.iter().map(|(email, until)| (email.clone(), Value::from(*until))).collect()).to_json()
    }

    pub fn wait(&mut self, account: &str, until: i64) {
        self.all.insert(account.to_string(), until);
        self.told.insert(account.to_string(), until);
    }

    /// Until when `email` is not to be asked, if that is still ahead.
    pub fn until(&self, email: &str, now: i64) -> Option<i64> {
        self.all.get(email).copied().filter(|until| now < *until)
    }

    /// Forget the waits that are over, so the file holds only accounts
    /// currently refused.
    pub fn prune(&mut self, now: i64) {
        let had = self.all.len();
        self.all.retain(|_, until| now < *until);
        self.dropped |= self.all.len() < had;
    }
}

#[cfg(test)]
#[path = "waits_tests.rs"]
mod tests;
