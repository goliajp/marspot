//! Who a kimi home is logged in as: the account `/me` names, and the
//! login its token file holds, so a number logged in to another account
//! keeps nothing read of the last one, across a restart too.

use std::collections::HashMap;
use std::path::Path;

use marspot_peer::json;

use super::super::feed::Account;

/// What a `/me` body calls the account: its address, or else its
/// nickname.
pub(in crate::plugins::usage) fn parse_label(body: &str) -> Option<String> {
    let v = json::parse(body).ok()?;
    v.str_at("user_id").filter(|id| !id.is_empty())?;
    let field = |key: &str| v.str_at(key).filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control));
    field("email").or(field("nickname")).map(str::to_string)
}

/// The account's id in a `/me` body.
pub(in crate::plugins::usage) fn parse_user_id(body: &str) -> Option<String> {
    let v = json::parse(body).ok()?;
    let id = v.str_at("user_id").filter(|id| !id.is_empty() && id.len() <= 128 && !id.chars().any(char::is_control))?;
    Some(id.to_string())
}

/// Whose login each kimi home held when last read: a hash of its
/// refresh token's subject (the account's id, never the token), kept
/// in `kimi-logins.tsv` beside the waits so a login changed while
/// marspot was not running is seen on the first pass after.
#[derive(Default)]
pub(in crate::plugins::usage) struct Subjects {
    by_name: HashMap<String, u64>,
    loaded: bool,
    written: String,
}

impl Subjects {
    /// Notes whose login home `name`'s token `file` holds.  True, with
    /// `name`'s row taken out of `held`, when it is another login than
    /// the one read last, in this run or before it: the row's numbers,
    /// address and id were the other account's.  A file without a
    /// subject says nothing either way.
    pub(in crate::plugins::usage) fn relogged(&mut self, waits: &Path, held: &mut Vec<Account>, name: &str, file: &Path) -> bool {
        if !self.loaded {
            self.loaded = true;
            self.written = std::fs::read_to_string(store(waits)).unwrap_or_default();
            self.by_name = self.written.lines().filter_map(|l| l.split_once('\t')).filter_map(|(n, h)| Some((n.to_string(), u64::from_str_radix(h, 16).ok()?))).collect();
        }
        let Some(subject) = super::super::login_read::kimi_subject(file) else { return false };
        // unkeyed: whoever can read this file in the state dir can read kimi's
        // own credentials too, which hold the subject in plain form
        let hash = fnv1a(subject.as_bytes());
        let other = self.by_name.insert(name.to_string(), hash).is_some_and(|was| was != hash);
        if other {
            held.retain(|a| a.name != name);
        }
        other
    }

    /// Forgets the homes that are gone and writes what changed.
    pub(in crate::plugins::usage) fn keep(&mut self, waits: &Path, known: impl Fn(&String) -> bool) {
        self.by_name.retain(|name, _| known(name));
        let mut rows: Vec<(&String, &u64)> = self.by_name.iter().collect();
        marspot_sort::by_key(&mut rows, |(n, _)| (*n).clone());
        let text: String = rows.iter().map(|(n, h)| format!("{n}\t{h:016x}\n")).collect();
        if text != self.written && super::super::feed::write_atomic(&store(waits), &text).is_ok() {
            self.written = text;
        }
    }
}

fn store(waits: &Path) -> std::path::PathBuf {
    waits.with_file_name("kimi-logins.tsv")
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3))
}
