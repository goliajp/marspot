//! An account's credential file as a sign of a login: the file
//! appearing, or the account in it changing.  The CLIs rewrite these
//! files on every token refresh (gemini about hourly per process), so a
//! write alone is not a login.
//!
//! What identifies the account is kept only as a hash in memory; the
//! token itself is never stored or logged.

use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use marspot_adapters::login::AFTER_LOGIN_S;

/// One file per account; more than this many paths are not expected.
const CAP: usize = 64;

#[derive(Clone, Copy, Debug)]
struct Cred {
    modified: Option<SystemTime>,
    identity: Option<u64>,
    login_at: Option<i64>,
    /// A hash of the whole text, to tell a write that changed it.
    content: Option<u64>,
    /// When the text last changed after the first reading.
    written: Option<i64>,
}

/// The credential files read so far.
#[derive(Debug, Default)]
pub(crate) struct CredFiles {
    by_path: HashMap<PathBuf, Cred>,
}

/// The account a credential file holds: its email, its account id, or
/// a hash of its refresh token or key, first found first.  `None` when
/// the text does not parse (caught mid-write).  Stable across a token
/// refresh: google keeps the refresh token, codex keeps the account id.
fn identity_of(text: &str) -> Option<u64> {
    let v = marspot_json::parse(text).ok()?;
    let paths: [&[&str]; 5] = [&["email"], &["tokens", "account_id"], &["refresh_token"], &["tokens", "refresh_token"], &["OPENAI_API_KEY"]];
    let mut h = DefaultHasher::new();
    match paths.iter().find_map(|p| Some((p, v.at(p)?.str().filter(|s| !s.is_empty())?))) {
        Some((p, s)) => (p, s).hash(&mut h),
        None => "none".hash(&mut h),
    }
    Some(h.finish())
}

fn hash(text: &str) -> u64 {
    let mut h = DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

fn unix(t: SystemTime) -> i64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

impl CredFiles {
    /// When `path` last showed a login, while that is under two minutes
    /// before `now`: the file appeared where there was none, or names
    /// another account than before.  The first reading of a file only
    /// learns its account.
    pub(crate) fn login_at(&mut self, path: &Path, now: i64) -> Option<i64> {
        let recent = |c: Option<&Cred>| c.and_then(|c| c.login_at).filter(|at| now - at < AFTER_LOGIN_S);
        let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        let prev = self.by_path.get(path).copied();
        if prev.is_some_and(|p| p.modified == modified) {
            return recent(prev.as_ref());
        }
        let next = match modified {
            None => Cred { modified: None, identity: None, login_at: prev.and_then(|p| p.login_at), content: None, written: prev.and_then(|p| p.written) },
            Some(m) => {
                let text = std::fs::read_to_string(path).ok();
                let Some((identity, content)) = text.and_then(|t| Some((identity_of(&t)?, hash(&t)))) else { return recent(prev.as_ref()) };
                let login_at = match prev {
                    None => None,
                    Some(p) if p.modified.is_none() || p.identity != Some(identity) => Some(unix(m)),
                    Some(p) => p.login_at,
                };
                let written = match prev {
                    None => None,
                    Some(p) if p.content != Some(content) => Some(unix(m)),
                    Some(p) => p.written,
                };
                Cred { modified, identity: Some(identity), login_at, content: Some(content), written }
            }
        };
        if self.by_path.len() >= CAP && prev.is_none() {
            self.by_path.clear();
        }
        self.by_path.insert(path.to_path_buf(), next);
        recent(Some(&next))
    }

    /// When `path`'s text last changed, as `login_at` last read it: a
    /// token refresh as well as a login, so this is a login only for a
    /// pane already seen in one.
    pub(crate) fn written_at(&self, path: &Path) -> Option<i64> {
        self.by_path.get(path).and_then(|c| c.written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> i64 {
        unix(SystemTime::now())
    }

    /// Writes `text` and moves the file's time on, so each write is seen
    /// as one even within the same clock tick.
    fn write(path: &Path, text: &str, at: i64) {
        std::fs::write(path, text).unwrap();
        let t = UNIX_EPOCH + std::time::Duration::from_secs(at as u64);
        std::fs::File::options().write(true).open(path).unwrap().set_modified(t).unwrap();
    }

    #[test]
    fn a_token_refresh_is_not_a_login_and_a_new_file_or_account_is() {
        let dir = std::env::temp_dir().join(format!("marspot-creds-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("oauth_creds.json");
        let t = now();
        let mut c = CredFiles::default();
        write(&path, r#"{"access_token":"a1","refresh_token":"r-one","expiry_date":1}"#, t - 30);
        assert_eq!(c.login_at(&path, t), None, "a file already there when first read");
        assert_eq!(c.written_at(&path), None);
        write(&path, r#"{"access_token":"a2","refresh_token":"r-one","expiry_date":2}"#, t - 10);
        assert_eq!(c.login_at(&path, t), None, "a refresh rewrites the file for the same account");
        assert_eq!(c.written_at(&path), Some(t - 10), "but its text changed");
        write(&path, r#"{"access_token":"a2","refresh_token":"r-one","expiry_date":2}"#, t - 8);
        assert_eq!((c.login_at(&path, t), c.written_at(&path)), (None, Some(t - 10)), "touched, same text");
        write(&path, r#"{"access_token":"a3","refresh_token":"r-two","expiry_date":3}"#, t - 5);
        assert_eq!(c.login_at(&path, t), Some(t - 5), "another account");
        assert_eq!(c.login_at(&path, t + AFTER_LOGIN_S - 6), Some(t - 5));
        assert_eq!(c.login_at(&path, t + AFTER_LOGIN_S - 5), None, "two minutes on");

        let codex = dir.join("auth.json");
        let mut c = CredFiles::default();
        assert_eq!(c.login_at(&codex, t), None, "no file yet");
        write(&codex, r#"{"tokens":{"account_id":"acc-1","refresh_token":"x1"},"last_refresh":"a"}"#, t - 3);
        assert_eq!(c.login_at(&codex, t), Some(t - 3), "a new file");
        write(&codex, r#"{"tokens":{"account_id":"acc-1","refresh_token":"x2"},"last_refresh":"b"}"#, t - 2);
        assert_eq!(c.login_at(&codex, t), Some(t - 3), "codex turns its refresh token over; the account stays");
        write(&codex, r#"{"tokens":{"account_id"#, t - 1);
        assert_eq!(c.login_at(&codex, t), Some(t - 3), "caught mid-write: read again later");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
