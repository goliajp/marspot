//! An account whose address is in its profile's config but whose login
//! is not stored yet (the CLI writes the address first) is never where
//! a pane goes, though the feed has a row for that address.

use super::super::profiles::{ProfileCache, profile_dir};
use super::*;
use marspot::cc_usage::CcAccount;
use marspot_term::test_env::TempDir;

const NOW: i64 = 1_793_856_780;

/// P2 logged in with room; P3 with an address and no stored login,
/// for which the feed has a row with no reading of its week (a row
/// whose status is `unknown` is no row at all).
fn world(tag: &str) -> (TempDir, Vec<CcAccount>) {
    let tmp = TempDir::new(tag);
    for (n, mail) in [(2u8, "p2@x"), (3, "p3@x")] {
        std::fs::create_dir_all(profile_dir(tmp.path(), n)).unwrap();
        std::fs::write(profile_dir(tmp.path(), n).join(".claude.json"), format!(r#"{{"oauthAccount":{{"emailAddress":"{mail}"}}}}"#)).unwrap();
    }
    log_in(&tmp, 2);
    let feed = format!(
        r#"{{"generated_at":"2026-11-05T05:33:00+00:00","accounts":[
            {{"name":"Claude 2","email":"p2@x","status":"allowed","utilization_5h":0.1,"utilization_7d":0.4,
              "reset_5h":null,"reset_7d":{},"model_limits":[],"collected_at":"2026-11-05T05:33:00+00:00"}},
            {{"name":"Claude 3","email":"p3@x","status":"allowed","utilization_5h":null,"utilization_7d":null,
              "reset_5h":null,"reset_7d":null,"model_limits":[],"collected_at":"2026-11-05T05:33:00+00:00"}}]}}"#,
        NOW + 86_400
    );
    (tmp, marspot::cc_usage::parse(&feed).expect("the feed parses").accounts)
}

fn log_in(tmp: &TempDir, n: u8) {
    std::fs::write(profile_dir(tmp.path(), n).join(".credentials.json"), r#"{"claudeAiOauth":{"accessToken":"none","expiresAt":1}}"#).unwrap();
}

/// The rooms of `numbers` as the scan builds them: addresses from the
/// profile cache, rows from the feed.
fn rooms(cache: &mut ProfileCache, tmp: &TempDir, accounts: &[CcAccount], numbers: &[u8]) -> Vec<(u8, Room)> {
    let mails = cache.read_in(tmp.path());
    let email = |p: u8| mails.iter().find(|(n, _)| *n == p).and_then(|(_, m)| m.clone());
    rooms_for(numbers, accounts, email, NOW)
}

#[test]
fn an_account_without_a_stored_login_is_never_chosen() {
    let (tmp, accounts) = world("cc-no-login");
    let mut cache = ProfileCache::default();
    let r = rooms(&mut cache, &tmp, &accounts, &[2, 3]);
    assert_eq!(r[1].1, Room::Unknown, "P3's row is not its room while nobody is logged in there");
    assert_eq!(best_profile(&r, 1, None), Some(2));
    assert_eq!(best_profile(&r, 1, Some("fable-5")), Some(2));
    let only = rooms(&mut cache, &tmp, &accounts, &[3]);
    assert_eq!(best_profile(&only, 1, None), None, "not even as the only candidate");
    assert_eq!(best_profile(&only, 1, Some("opus-5-5")), None);
}

/// The same account once its login is stored is one to go to.
#[test]
fn an_account_with_a_stored_login_and_an_address_is_chosen() {
    let (tmp, accounts) = world("cc-login-stored");
    let mut cache = ProfileCache::default();
    log_in(&tmp, 3);
    let r = rooms(&mut cache, &tmp, &accounts, &[2, 3]);
    assert_ne!(r[1].1, Room::Unknown);
    assert_eq!(best_profile(&r, 1, None), Some(2), "a reading with room comes before no reading");
    assert_eq!(best_profile(&rooms(&mut cache, &tmp, &accounts, &[3]), 1, None), Some(3));
    assert_eq!(best_profile(&r, 3, None), Some(2));
}
