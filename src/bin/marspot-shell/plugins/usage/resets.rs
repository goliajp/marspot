//! One pass over the accounts' stored resets: Codex from what the
//! collector read itself from each account's app-server; Kimi, which
//! has none, as an empty list.  Claude's are not read by marspot yet,
//! so a Claude account has no reading.  Each reading goes to the store.

use std::path::PathBuf;

use marspot::agent_resets::{AccountResets, Resets as Reading};
use marspot_term::{lx_info, lx_warn};

use super::feed::Account;
use super::resets_store::ResetStore;
use super::samples::profile_of;

pub(super) struct Resets {
    store: ResetStore,
}

impl Resets {
    /// `usage` is the directory of the feeds.
    pub(super) fn new(usage: PathBuf, now: i64) -> Resets {
        Resets { store: ResetStore::new(usage, now) }
    }

    /// `own` is what the collector read from the Codex accounts itself.
    pub(super) fn pass(&mut self, own: Vec<AccountResets>, kimi: &[Account], now: i64) {
        let mut readings = own;
        for a in kimi.iter().filter(|a| a.has_reading()) {
            let Some(profile) = profile_of(&a.name) else { continue };
            readings.push(AccountResets { agent: "kimi".into(), profile, name: a.name.clone(), resets: Reading::none(now, "none") });
        }
        if readings.is_empty() {
            return;
        }
        match self.store.record(readings, now) {
            Ok(0) => {}
            Ok(n) => lx_info!("usage.resets.recorded", "stored resets read", rows = n),
            Err(e) => {
                // the file is derived from the facts: none that failed to land
                lx_warn!("usage.resets.record_failed", &e.to_string());
                return;
            }
        }
        if let Err(e) = self.store.write(now) {
            lx_warn!("usage.resets.write_failed", &e.to_string());
        }
    }

    #[cfg(test)]
    pub(super) fn store(&self) -> &ResetStore {
        &self.store
    }
}

#[cfg(test)]
#[path = "resets_tests.rs"]
mod tests;
