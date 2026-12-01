//! Each account's address, kept apart from the feed other programs
//! read: the collector matches a Claude login to its last numbers by
//! address, and marspot's panels show it.

use std::collections::BTreeMap;
use std::path::Path;

use marspot::cc_usage::emails;

use super::feed::Account;

/// Write the addresses of `accounts` beside `feed`, when they changed.
pub(super) fn save(feed: &Path, accounts: &[Account]) -> std::io::Result<()> {
    let names: BTreeMap<String, String> =
        accounts.iter().filter(|a| !a.email.is_empty()).map(|a| (a.name.clone(), a.email.clone())).collect();
    let path = emails::path_beside(feed);
    if emails::read(&path) == names {
        return Ok(());
    }
    super::feed::write_atomic(&path, &emails::render(&names))
}

/// Give each account loaded from `feed` without an address the one kept
/// for its name.  A row of an older feed has its own.
pub(super) fn restore(feed: &Path, accounts: &mut [Account]) {
    let names = emails::read(&emails::path_beside(feed));
    for a in accounts.iter_mut().filter(|a| a.email.is_empty()) {
        if let Some(email) = names.get(&a.name) {
            a.email.clone_from(email);
        }
    }
}
