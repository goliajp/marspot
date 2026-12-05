//! Which feed row is a number's reading.
//!
//! The feed reads each account with the login stored at one number and
//! says which (`profile`), with the account id that number's config
//! named when it was read.  A number's reading is the row read at that
//! number, and only while its config names the same account id: an
//! address alone can name a row read at another number, and a number
//! whose config named one address after another was handed each of
//! those numbers' readings in turn.  A row that does not say where it
//! was read, as on a feed written before rows did, is found by address.

use marspot::cc_usage::{CcAccount, CcUsage};
use marspot_term::id_hash::IdMap;

use super::allocation_inputs::first_of;

/// What the feed has for one number.
#[derive(Debug, PartialEq)]
pub(super) enum Found<'a> {
    Row(&'a CcAccount),
    /// The feed has no row for it.
    Unread,
    /// A row the address or the number leads to is not this number's
    /// login: why, for the log.
    Elsewhere(String),
}

/// The row of `usage` that is number `p`'s reading, its config naming
/// `mail` and the account id `id` now.
pub(super) fn row_of<'a>(usage: &'a CcUsage, p: u8, mail: Option<&str>, id: Option<&str>) -> Found<'a> {
    if let Some(row) = usage.accounts.iter().find(|a| a.read_at_profile == Some(p)) {
        // a config with no account id (one written by hand, or by an
        // older CLI) is compared by the address it names, still only
        // with the row read at its own number
        let same = match (row.account_id.as_deref(), id) {
            (Some(read), Some(now)) => read == now,
            _ => !row.email.is_empty() && mail == Some(row.email.as_str()),
        };
        return if same { Found::Row(row) } else { Found::Elsewhere("why=another_login_since_read".into()) };
    }
    let Some(row) = mail.and_then(|m| usage.accounts.iter().find(|a| a.email == m)) else { return Found::Unread };
    match row.read_at_profile {
        None => Found::Row(row),
        Some(q) => Found::Elsewhere(format!("why=read_at_another_number read_at={q}")),
    }
}

/// The account id `ids` has for `p`.
pub(super) fn id_of(ids: &[(u8, Option<String>)], p: u8) -> Option<&str> {
    ids.iter().find(|(n, _)| *n == p).and_then(|(_, id)| id.as_deref())
}

/// The numbers the plan counts whose reading cannot be told apart from
/// another number's, and why.
pub(super) fn unattributed(profiles: &[(u8, Option<String>)], ids: &[(u8, Option<String>)], usage: &CcUsage) -> Vec<(u8, String)> {
    profiles
        .iter()
        .filter(|(p, _)| first_of(profiles, *p) == *p)
        .filter_map(|(p, mail)| match row_of(usage, *p, mail.as_deref(), id_of(ids, *p)) {
            Found::Elsewhere(why) => Some((*p, why)),
            _ => None,
        })
        .collect()
}

/// One log line when a number's reading starts to be left out, or is
/// left out for another reason; none while it stays so.  Bounded by
/// the profiles that exist.
#[derive(Debug, Default)]
pub(super) struct Unattributed {
    said: IdMap<u8, String>,
}

impl Unattributed {
    pub(super) fn lines(&mut self, now: Vec<(u8, String)>) -> Vec<(&'static str, String)> {
        self.said.retain(|p, _| now.iter().any(|(n, _)| n == p));
        let mut log = Vec::new();
        for (p, why) in now {
            if self.said.get(&p) != Some(&why) {
                log.push(("alloc.reading_unattributed", format!("profile={p} {why}")));
                self.said.insert(p, why);
            }
        }
        log
    }
}

#[cfg(test)]
#[path = "allocation_attrib_tests.rs"]
mod tests;
