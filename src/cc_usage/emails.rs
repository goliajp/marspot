//! The address of each account a usage feed names, kept beside the feed
//! in a file of marspot's own (`claude-emails.json` next to
//! `claude-usage.json`).
//!
//! The feeds are read by other programs and carry no address; marspot's
//! panels and account choices still match rows by one.  A feed written
//! before the feeds lost theirs still has it in each row, and a row's
//! own address wins.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use marspot_peer::json::{self, Value};

/// The address file beside `feed`.
pub fn path_beside(feed: &Path) -> PathBuf {
    let stem = feed.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    let agent = stem.strip_suffix("-usage").unwrap_or(stem);
    feed.with_file_name(format!("{agent}-emails.json"))
}

/// The file's text: account name to address.
pub fn render(names: &BTreeMap<String, String>) -> String {
    Value::Obj(names.iter().map(|(name, email)| (name.clone(), Value::from(email.as_str()))).collect()).to_json()
}

/// Account name to address; empty when the file is missing or unreadable.
pub fn read(path: &Path) -> BTreeMap<String, String> {
    let Ok(Value::Obj(kv)) = json::parse(&std::fs::read_to_string(path).unwrap_or_default()) else {
        return BTreeMap::new();
    };
    let mut names = BTreeMap::new();
    names.extend(kv.into_iter().filter_map(|(name, email)| Some((name, email.str()?.to_string()))));
    names
}

/// Give each row without an address the one the file beside `feed` has
/// for its name.
pub(super) fn fill<'a>(feed: &Path, rows: impl Iterator<Item = (&'a str, &'a mut String)>) {
    let mut names: Option<BTreeMap<String, String>> = None;
    for (name, email) in rows {
        if email.is_empty() {
            let names = names.get_or_insert_with(|| read(&path_beside(feed)));
            if let Some(found) = names.get(name) {
                email.clone_from(found);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_sits_beside_its_feed_and_reads_back() {
        let dir = marspot_term::test_env::TempDir::new("usage-emails");
        let feed = dir.join("usage/codex-usage.json");
        assert_eq!(path_beside(&feed), dir.join("usage/codex-emails.json"));
        let names: BTreeMap<String, String> = [("Codex 1".to_string(), "a@b".to_string())].into();
        std::fs::create_dir_all(dir.join("usage")).unwrap();
        std::fs::write(path_beside(&feed), render(&names)).unwrap();
        assert_eq!(read(&path_beside(&feed)), names);
        assert!(read(&dir.join("missing.json")).is_empty());
    }
}
