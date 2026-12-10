//! The account profiles on this machine and the address each one is
//! logged in as.

use marspot_term::id_hash::IdMap;
use marspot_usage_claude::login::Stored;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(crate) use marspot_usage_claude::dirs::discover_profiles_in;
use marspot_usage_claude::dirs::{account_id_in, email_in_text};

/// Scan `$HOME` for `.claude-profile-N` directories and return the
/// profile numbers, sorted ascending.  This is the source of truth
/// for the badge-click cycle — add a `~/.claude-profile-5` dir and the
/// cycle picks it up on the next click, no code change and no shell
/// alias: the switch sets `CLAUDE_CONFIG_DIR` itself.  The default `.claude` (P0) is deliberately
/// not part of the cycle, matching the previous hardcoded 1→2→3 loop.
pub(crate) fn discover_profiles() -> Vec<u8> {
    let Some(home) = std::env::var_os("HOME") else {
        return Vec::new();
    };
    discover_profiles_in(Path::new(&home))
}

/// Read a profile's account address out of its own config.
///
/// The feed is keyed by address, the pane is keyed by directory, and
/// this is the only thing on the machine that ties the two together.
pub(super) fn profile_email(home: &Path, profile: u8) -> Option<String> {
    email_in(&config_of(home, profile))
}

/// The account address in one `.claude.json`.
pub(crate) fn email_in(config: &Path) -> Option<String> {
    email_in_text(&std::fs::read_to_string(config).ok()?)
}

fn config_of(home: &Path, profile: u8) -> PathBuf {
    home.join(format!(".claude-profile-{profile}/.claude.json"))
}

/// How long the keychain is given to say whether one profile's login
/// is stored: the scan and the menus wait on the answer.
const KEYCHAIN_ASK: Duration = Duration::from_secs(2);

/// A profile whose keychain did not answer is asked again after this,
/// then after twice as long each time up to [`UNKNOWN_MAX`].
const UNKNOWN_FIRST: Duration = Duration::from_secs(2);
const UNKNOWN_MAX: Duration = Duration::from_secs(64);

/// Whether a login is stored for claude config directory `dir` under
/// the user's `home`: the keychain entry the CLI names after the
/// directory, else the `.credentials.json` it writes where it has no
/// keychain.  `None` when that is not known (a keychain that is locked
/// or does not answer in [`KEYCHAIN_ASK`]).  An address in `.claude.json`
/// without a stored login is a login still in progress, and no account
/// to use.
pub(crate) fn login_stored(dir: &Path, home: &Path) -> Option<bool> {
    answer(stored(dir, home))
}

fn answer(stored: Stored) -> Option<bool> {
    match stored {
        Stored::Login(_) | Stored::Leftover(_) => Some(true),
        Stored::Absent => Some(false),
        Stored::Unreadable => None,
    }
}

fn in_keychain(dir: &Path, home: &Path) -> Stored {
    marspot_usage_claude::login::read_login_within(dir, home, KEYCHAIN_ASK)
}

#[cfg(not(test))]
fn stored(dir: &Path, home: &Path) -> Stored {
    in_keychain(dir, home)
}

// tests run against a keychain with no entries: the file alone counts
#[cfg(test)]
fn stored(dir: &Path, _home: &Path) -> Stored {
    std::fs::read_to_string(dir.join(".credentials.json")).map_or(Stored::Absent, |t| marspot_usage_claude::login::parse_stored(&t))
}

/// What a stored login is looked for in, as it was when asked: the
/// profile's `.credentials.json`, its `.claude.json` and the user's
/// login keychain.  A login being stored changes one of them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Seen {
    file: Option<Stamp>,
    config: Option<Stamp>,
    keychain: Option<Stamp>,
}

/// The last [`login_stored`] answer for a profile, under the address
/// it was asked for and what it was looked for in then.
struct Check {
    email: String,
    seen: Seen,
    stored: Option<bool>,
    at: Instant,
    /// How long an unknown answer is kept.
    wait: Duration,
}

impl Check {
    /// Whether the answer still holds: a stored login while its file and
    /// the keychain stay as they were, no login until something it is
    /// looked for in changes, an unknown one also until its wait is over.
    fn holds(&self, email: &str, seen: &Seen) -> bool {
        self.email == email
            && match self.stored {
                Some(true) => self.seen.file == seen.file && self.seen.keychain == seen.keychain,
                Some(false) => self.seen == *seen,
                None => self.seen == *seen && self.at.elapsed() < self.wait,
            }
    }
}

/// One profile whose login the keychain is to be asked about.
struct Ask {
    profile: u8,
    email: String,
    seen: Seen,
}

/// [`Ask`] with its answer.
struct Answered {
    ask: Ask,
    stored: Option<bool>,
}

/// Which version of a file or directory was read.  A directory's mtime
/// moves when an entry is added, removed or renamed; a rewrite by rename
/// moves the inode.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Stamp {
    ino: u64,
    size: u64,
    mtime_ns: i128,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    Some(Stamp {
        ino: m.ino(),
        size: m.size(),
        mtime_ns: m.mtime() as i128 * 1_000_000_000 + m.mtime_nsec() as i128,
    })
}

/// The one [`ProfileCache`]: the scan and every menu ask it.
static SHARED: std::sync::Mutex<Option<ProfileCache>> = std::sync::Mutex::new(None);

fn with_shared<T>(f: impl FnOnce(&mut ProfileCache) -> T) -> T {
    f(SHARED.lock().unwrap().get_or_insert_with(ProfileCache::default))
}

/// Bring [`SHARED`] up to date for `home`.  The keychain is asked with
/// the lock released: a keychain that does not answer holds up only the
/// caller that asked, not every other reader of the cache.
fn refresh_shared(home: &Path) {
    let asks = with_shared(|c| c.due(home));
    if asks.is_empty() {
        return;
    }
    let answered = ask_all(home, asks);
    with_shared(|c| c.store(answered));
}

fn ask_all(home: &Path, asks: Vec<Ask>) -> Vec<Answered> {
    asks.into_iter().map(|ask| Answered { stored: login_stored(&profile_dir(home, ask.profile), home), ask }).collect()
}

/// Every profile in `$HOME`, in order, with the address logged in there:
/// a stat of each, a file read only where one changed since anyone asked.
pub(crate) fn logins() -> Vec<(u8, Option<String>)> {
    let Some(home) = std::env::var_os("HOME") else {
        return Vec::new();
    };
    refresh_shared(Path::new(&home));
    with_shared(|c| c.listed())
}

/// Every profile in `$HOME`, in order, with the provider's id of the
/// account logged in there (`oauthAccount.accountUuid`), from the same
/// cache as [`logins`].
pub(crate) fn login_ids() -> Vec<(u8, Option<String>)> {
    let Some(home) = std::env::var_os("HOME") else {
        return Vec::new();
    };
    refresh_shared(Path::new(&home));
    with_shared(|c| c.ids_listed())
}

/// The directory of claude's profile `profile` under `home`.
pub(crate) fn profile_dir(home: &Path, profile: u8) -> PathBuf {
    home.join(format!(".claude-profile-{profile}"))
}

/// [`discover_profiles`] and [`profile_email`] for the scan, which asks
/// every two seconds: `$HOME` is listed again only when its mtime moved,
/// and a `.claude.json` (about 300 KB each here) is read again only
/// when it changed.  A profile's address and id are given only while a
/// login is stored for it ([`login_stored`]), asked again as
/// [`Check::holds`] says: never while a stored login's file stays as it
/// was, and while none is, only after the credential file, the config
/// or the login keychain changed.  Bounded by the profiles that exist.
#[derive(Default)]
pub(super) struct ProfileCache {
    home: Option<(PathBuf, Stamp, Vec<u8>)>,
    /// Each profile's config as last read: its address and account id.
    emails: IdMap<u8, (Stamp, Option<String>, Option<String>)>,
    logins: IdMap<u8, Check>,
    pub(super) reads: u64,
    pub(super) checks: u64,
}

impl ProfileCache {
    /// Every profile in `$HOME`, in order, with its account address.
    #[cfg(test)]
    pub(super) fn read(&mut self) -> Vec<(u8, Option<String>)> {
        match std::env::var_os("HOME") {
            Some(home) => self.read_in(Path::new(&home)),
            None => Vec::new(),
        }
    }

    #[cfg(test)]
    pub(super) fn ids_in(&mut self, home: &Path) -> Vec<(u8, Option<String>)> {
        self.read_in(home);
        self.ids_listed()
    }

    /// [`Self::due`], the keychain asked, [`Self::store`] and
    /// [`Self::listed`], in one go, for a cache of the caller's own.
    #[cfg(test)]
    pub(super) fn read_in(&mut self, home: &Path) -> Vec<(u8, Option<String>)> {
        let asks = self.due(home);
        let answered = ask_all(home, asks);
        self.store(answered);
        self.listed()
    }

    /// Read what changed under `home` and say which profiles' logins
    /// are to be asked about.
    fn due(&mut self, home: &Path) -> Vec<Ask> {
        let Some(now) = stamp(home) else {
            self.home = None;
            self.emails.clear();
            self.logins.clear();
            return Vec::new();
        };
        let profiles = match &self.home {
            Some((path, was, profiles)) if path == home && *was == now => profiles.clone(),
            _ => {
                if self.home.as_ref().is_some_and(|(path, ..)| path != home) {
                    self.emails.clear();
                    self.logins.clear();
                }
                self.reads += 1;
                let profiles = discover_profiles_in(home);
                self.home = Some((home.to_path_buf(), now, profiles.clone()));
                profiles
            }
        };
        self.emails.retain(|p, _| profiles.contains(p));
        self.logins.retain(|p, _| profiles.contains(p));
        let keychain = stamp(&home.join("Library/Keychains/login.keychain-db"));
        let mut asks = Vec::new();
        for p in profiles {
            let Some(email) = self.email(home, p) else {
                // a login removed while the address is gone is asked again when it comes back
                self.logins.remove(&p);
                continue;
            };
            let config = self.emails.get(&p).map(|(s, ..)| *s);
            let seen = Seen { file: stamp(&profile_dir(home, p).join(".credentials.json")), config, keychain };
            if !self.logins.get(&p).is_some_and(|c| c.holds(&email, &seen)) {
                asks.push(Ask { profile: p, email, seen });
            }
        }
        asks
    }

    /// Keep the answers to [`Self::due`]'s asks.
    fn store(&mut self, answered: Vec<Answered>) {
        for Answered { ask, stored } in answered {
            self.checks += 1;
            let wait = match self.logins.get(&ask.profile) {
                Some(c) if stored.is_none() && c.stored.is_none() && c.email == ask.email => (c.wait * 2).min(UNKNOWN_MAX),
                _ => UNKNOWN_FIRST,
            };
            self.logins.insert(ask.profile, Check { email: ask.email, seen: ask.seen, stored, at: Instant::now(), wait });
        }
    }

    /// Every profile as last listed, with its address where a login is
    /// stored with it; not known counts as stored.
    fn listed(&self) -> Vec<(u8, Option<String>)> {
        self.signed().map(|(p, row)| (p, row.map(|(email, _)| email.clone()))).collect()
    }

    /// [`Self::listed`] with each account's id instead of its address.
    fn ids_listed(&self) -> Vec<(u8, Option<String>)> {
        self.signed().map(|(p, row)| (p, row.and_then(|(_, id)| id.clone()))).collect()
    }

    fn signed(&self) -> impl Iterator<Item = (u8, Option<(&String, &Option<String>)>)> {
        let profiles = self.home.as_ref().map_or(&[][..], |(_, _, p)| p.as_slice());
        profiles.iter().map(|&p| {
            let row = self.emails.get(&p).and_then(|(_, email, id)| Some((email.as_ref()?, id)));
            let stored = |(email, _): &(&String, &Option<String>)| self.logins.get(&p).is_some_and(|c| c.email == **email && c.stored != Some(false));
            (p, row.filter(stored))
        })
    }

    fn email(&mut self, home: &Path, profile: u8) -> Option<String> {
        let Some(now) = stamp(&config_of(home, profile)) else {
            self.emails.remove(&profile);
            return None;
        };
        if let Some((was, email, _)) = self.emails.get(&profile)
            && *was == now
        {
            return email.clone();
        }
        self.reads += 1;
        let body = std::fs::read_to_string(config_of(home, profile)).ok();
        let email = body.as_deref().and_then(email_in_text);
        let id = body.as_deref().and_then(account_id_in);
        self.emails.insert(profile, (now, email.clone(), id));
        email
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(addr: &str) -> String {
        format!("{{\n  \"oauthAccount\": {{\n    \"emailAddress\": \"{addr}\"\n  }}\n}}\n")
    }

    /// A stored login as the CLI writes it where it has no keychain; no
    /// token in it is one.
    const LOGIN: &str = r#"{"claudeAiOauth":{"accessToken":"none","expiresAt":1}}"#;

    /// The CLI writes the address before the login is finished: until a
    /// login is stored the profile has no address and no id, and it has
    /// both from the moment one is.  Asked once while it is there.
    #[test]
    fn an_address_without_a_stored_login_is_no_login() {
        let tmp = marspot_term::test_env::TempDir::new("cc-profile-login");
        let home = tmp.path();
        std::fs::create_dir_all(profile_dir(home, 4)).unwrap();
        std::fs::write(config_of(home, 4), "{\"oauthAccount\":{\"accountUuid\":\"u4\",\"emailAddress\":\"d@x\"}}").unwrap();
        let mut cache = ProfileCache::default();
        assert_eq!(cache.read_in(home), vec![(4u8, None)]);
        assert_eq!(cache.ids_in(home), vec![(4u8, None)]);
        assert_eq!(login_stored(&profile_dir(home, 4), home), Some(false));

        std::fs::write(profile_dir(home, 4).join(".credentials.json"), LOGIN).unwrap();
        assert_eq!(cache.read_in(home), vec![(4u8, Some("d@x".to_string()))], "counted at once");
        assert_eq!(cache.ids_in(home), vec![(4u8, Some("u4".to_string()))]);
        let checks = cache.checks;
        cache.read_in(home);
        assert_eq!(cache.checks, checks, "a stored login is not asked again");
    }

    /// A stored login that goes away while the address stays (a logout,
    /// then a login started again) is no longer counted once the keychain
    /// or the credential file it was in changes.
    #[test]
    fn a_removed_login_is_no_login_again() {
        let tmp = marspot_term::test_env::TempDir::new("cc-profile-logout");
        let home = tmp.path();
        std::fs::create_dir_all(profile_dir(home, 5)).unwrap();
        std::fs::write(config_of(home, 5), config("e@x")).unwrap();
        std::fs::write(profile_dir(home, 5).join(".credentials.json"), LOGIN).unwrap();
        let mut cache = ProfileCache::default();
        assert_eq!(cache.read_in(home), vec![(5u8, Some("e@x".to_string()))]);

        std::fs::remove_file(profile_dir(home, 5).join(".credentials.json")).unwrap();
        assert_eq!(cache.read_in(home), vec![(5u8, None)], "the credential file went away");

        std::fs::write(profile_dir(home, 5).join(".credentials.json"), LOGIN).unwrap();
        assert_eq!(cache.read_in(home), vec![(5u8, Some("e@x".to_string()))]);
        let keychains = home.join("Library/Keychains");
        std::fs::create_dir_all(&keychains).unwrap();
        std::fs::write(keychains.join("login.keychain-db"), "a").unwrap();
        let checks = cache.checks;
        cache.read_in(home);
        assert_eq!(cache.checks, checks + 1, "a stored login is asked again when the keychain changes");
    }

    /// Move profile `p`'s last answer `by` into the past.
    fn age(cache: &mut ProfileCache, p: u8, by: Duration) {
        let c = cache.logins.get_mut(&p).unwrap();
        c.at = c.at.checked_sub(by).unwrap();
    }

    /// A profile with an address and no login is not asked again while
    /// nothing a login is stored in changed, however long that is, and is
    /// asked again once the keychain, the config or the credential file
    /// changes.
    #[test]
    fn no_login_is_asked_again_only_after_a_change() {
        let tmp = marspot_term::test_env::TempDir::new("cc-profile-no-login-stamps");
        let home = tmp.path();
        std::fs::create_dir_all(profile_dir(home, 2)).unwrap();
        std::fs::write(config_of(home, 2), config("n@x")).unwrap();
        let mut cache = ProfileCache::default();
        assert_eq!(cache.read_in(home), vec![(2u8, None)]);
        assert_eq!(cache.checks, 1);
        age(&mut cache, 2, Duration::from_secs(600));
        assert_eq!(cache.read_in(home), vec![(2u8, None)]);
        assert_eq!(cache.checks, 1, "nothing changed in ten minutes, nothing asked");

        let keychains = home.join("Library/Keychains");
        std::fs::create_dir_all(&keychains).unwrap();
        std::fs::write(keychains.join("login.keychain-db"), "a").unwrap();
        cache.read_in(home);
        assert_eq!(cache.checks, 2, "the keychain changed");
        cache.read_in(home);
        assert_eq!(cache.checks, 2);
        std::fs::write(keychains.join("login.keychain-db"), "ab").unwrap();
        cache.read_in(home);
        assert_eq!(cache.checks, 3, "the keychain changed again");

        std::fs::write(config_of(home, 2), config("n@x") + "\n").unwrap();
        assert_eq!(cache.read_in(home), vec![(2u8, None)]);
        assert_eq!(cache.checks, 4, "the config changed, its address did not");

        std::fs::write(profile_dir(home, 2).join(".credentials.json"), LOGIN).unwrap();
        assert_eq!(cache.read_in(home), vec![(2u8, Some("n@x".to_string()))]);
        assert_eq!(cache.checks, 5, "the credential file appeared");
    }

    /// A login that cannot be read is not known: the profile counts as
    /// logged in, and it is asked again after a wait that doubles each
    /// time the answer is still not known.
    #[test]
    fn an_unknown_login_is_asked_again_after_a_growing_wait() {
        let tmp = marspot_term::test_env::TempDir::new("cc-profile-unknown");
        let home = tmp.path();
        std::fs::create_dir_all(profile_dir(home, 5)).unwrap();
        std::fs::write(config_of(home, 5), config("u@x")).unwrap();
        // cut short, as a read that did not finish
        std::fs::write(profile_dir(home, 5).join(".credentials.json"), &LOGIN[..20]).unwrap();
        let mut cache = ProfileCache::default();
        assert_eq!(cache.read_in(home), vec![(5u8, Some("u@x".to_string()))], "not known counts as stored");
        assert_eq!(cache.checks, 1);
        cache.read_in(home);
        assert_eq!(cache.checks, 1, "within the first wait");
        age(&mut cache, 5, UNKNOWN_FIRST);
        cache.read_in(home);
        assert_eq!(cache.checks, 2, "the first wait is over");
        age(&mut cache, 5, UNKNOWN_FIRST);
        cache.read_in(home);
        assert_eq!(cache.checks, 2, "the second wait is twice as long");
        age(&mut cache, 5, UNKNOWN_FIRST * 2);
        cache.read_in(home);
        assert_eq!(cache.checks, 3);
        for _ in 0..10 {
            age(&mut cache, 5, UNKNOWN_MAX);
            cache.read_in(home);
        }
        assert_eq!(cache.logins.get(&5).unwrap().wait, UNKNOWN_MAX, "the wait stops growing");
    }

    /// The keychain is asked through `security`: an entry it has not is
    /// no login, and one that is locked or does not answer within
    /// [`KEYCHAIN_ASK`] is not known.
    #[test]
    fn a_keychain_that_does_not_answer_is_not_known_within_the_bound() {
        let tmp = marspot_term::test_env::TempDir::new("cc-profile-keychain");
        let home = tmp.path();
        let dir = profile_dir(home, 1);
        std::fs::create_dir_all(&dir).unwrap();
        let ask = |body: &str| {
            let at = home.join("security");
            std::fs::write(&at, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&at, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
            marspot_usage_claude::login::with_keychain(at, || answer(in_keychain(&dir, home)))
        };
        assert_eq!(ask("exit 44"), Some(false), "no such entry");
        assert_eq!(ask("exit 36"), None, "locked");
        let start = Instant::now();
        assert_eq!(ask("exec sleep 60"), None, "no answer");
        let took = start.elapsed();
        assert!(took >= KEYCHAIN_ASK && took < KEYCHAIN_ASK + Duration::from_secs(3), "{took:?}");
        assert_eq!(ask(&format!("echo '{LOGIN}'")), Some(true), "an entry");
    }

    #[test]
    fn an_unchanged_profile_is_not_read_again() {
        let home = std::env::temp_dir().join(format!("cc-profile-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        for n in [1u8, 3] {
            std::fs::create_dir_all(home.join(format!(".claude-profile-{n}"))).unwrap();
        }
        std::fs::write(config_of(&home, 1), config("a@x")).unwrap();
        std::fs::write(profile_dir(&home, 1).join(".credentials.json"), LOGIN).unwrap();
        let mut cache = ProfileCache::default();
        let want = vec![(1u8, Some("a@x".to_string())), (3u8, None)];
        assert_eq!(cache.read_in(&home), want);
        assert_eq!(cache.reads, 2, "the home listing and one config");
        assert_eq!(cache.read_in(&home), want);
        assert_eq!(cache.reads, 2, "nothing changed, nothing read");

        std::fs::write(config_of(&home, 1), config("bb@x")).unwrap();
        assert_eq!(cache.read_in(&home)[0].1.as_deref(), Some("bb@x"));
        assert_eq!(cache.reads, 3, "a changed config is read again");

        std::fs::create_dir_all(home.join(".claude-profile-2")).unwrap();
        let got: Vec<u8> = cache.read_in(&home).into_iter().map(|(n, _)| n).collect();
        assert_eq!(got, vec![1, 2, 3], "a new profile shows up");
        assert_eq!(cache.reads, 4);
        std::fs::remove_dir_all(&home).unwrap();
        assert!(cache.read_in(&home).is_empty());
    }
}
