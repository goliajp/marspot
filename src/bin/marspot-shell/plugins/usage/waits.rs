//! Until when each account's usage endpoint is not to be asked.

use std::collections::BTreeMap;

use marspot_peer::json::{self, Value};

/// Until when each account's usage endpoint is not to be called, by
/// address.  Kept in a file so a restart does not walk straight back
/// into a refusal.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Waits(BTreeMap<String, i64>);

impl Waits {
    pub(super) fn parse(text: &str) -> Waits {
        let Ok(Value::Obj(kv)) = json::parse(text) else {
            return Waits::default();
        };
        Waits(kv.into_iter().filter_map(|(email, until)| Some((email, until.i64()?))).collect())
    }

    pub(super) fn to_json(&self) -> String {
        Value::Obj(self.0.iter().map(|(email, until)| (email.clone(), Value::from(*until))).collect()).to_json()
    }

    pub(super) fn wait(&mut self, account: &str, until: i64) {
        self.0.insert(account.to_string(), until);
    }

    /// Until when `email` is not to be asked, if that is still ahead.
    pub(super) fn until(&self, email: &str, now: i64) -> Option<i64> {
        self.0.get(email).copied().filter(|until| now < *until)
    }

    /// Forget the waits that are over, so the file holds only accounts
    /// currently refused.
    pub(super) fn prune(&mut self, now: i64) {
        self.0.retain(|_, until| now < *until);
    }
}
