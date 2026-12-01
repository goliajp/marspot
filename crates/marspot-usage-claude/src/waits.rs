//! Until when each account's usage endpoint is not to be asked.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::Path;

use marspot_json::{self as json, Value};

/// Until when each account's usage endpoint is not to be called, by
/// address.  Kept in a file so a restart does not walk straight back
/// into a refusal.
#[derive(Debug, Default, PartialEq)]
pub struct Waits(BTreeMap<String, i64>);

impl Waits {
    pub fn parse(text: &str) -> Waits {
        let Ok(Value::Obj(kv)) = json::parse(text) else {
            return Waits::default();
        };
        let mut waits = BTreeMap::new();
        waits.extend(kv.into_iter().filter_map(|(email, until)| Some((email, until.i64()?))));
        Waits(waits)
    }

    /// The waits kept in `path`; none when it is missing or unreadable.
    pub fn load(path: &Path) -> Waits {
        Waits::parse(&std::fs::read_to_string(path).unwrap_or_default())
    }

    /// Replace `path` with these waits, readable by this user only: it
    /// names the accounts.  Each process writes through its own
    /// temporary file, so two writers never mix one.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
        f.write_all(self.to_json().as_bytes())?;
        drop(f);
        std::fs::rename(&tmp, path)
    }

    pub fn to_json(&self) -> String {
        Value::Obj(self.0.iter().map(|(email, until)| (email.clone(), Value::from(*until))).collect()).to_json()
    }

    pub fn wait(&mut self, account: &str, until: i64) {
        self.0.insert(account.to_string(), until);
    }

    /// Until when `email` is not to be asked, if that is still ahead.
    pub fn until(&self, email: &str, now: i64) -> Option<i64> {
        self.0.get(email).copied().filter(|until| now < *until)
    }

    /// Forget the waits that are over, so the file holds only accounts
    /// currently refused.
    pub fn prune(&mut self, now: i64) {
        self.0.retain(|_, until| now < *until);
    }
}
