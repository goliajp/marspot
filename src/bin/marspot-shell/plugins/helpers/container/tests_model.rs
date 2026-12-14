//! The account of a container helper whose model was filled in for it
//! (the parent pane's) against one whose caller named it.

use std::time::{Duration, Instant};

use marspot_peer::control::{AgentKind, ErrorCode};
use marspot_term::test_env::{EnvGuard, TempDir};

use super::{login, records};
use crate::plugins::usage::for_helpers::{Credits, Want};

const MODEL: &str = "claude-fable-5-2";

/// Claude profiles 1 and 2 under a fresh `HOME`, each with a login of
/// ten hours and almost no Fable left in a feed written now.
fn spent_home(tag: &str) -> (TempDir, EnvGuard) {
    let dir = TempDir::new(tag);
    let mut env = EnvGuard::new();
    env.set("HOME", dir.path()).set("MARSPOT_STATE_DIR", dir.join("state"));
    let now = records::now_ms() as i64 / 1000;
    let at = crate::plugins::usage::iso_utc(now);
    let renews = now + 50 * 3600;
    let mut rows = Vec::new();
    for n in 1u8..=2 {
        let profile = dir.join(format!(".claude-profile-{n}"));
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(profile.join(".claude.json"), format!(r#"{{"oauthAccount":{{"emailAddress":"{tag}{n}@example"}}}}"#)).unwrap();
        let ends = (now + 10 * 3600) * 1000;
        std::fs::write(profile.join(".credentials.json"), format!(r#"{{"claudeAiOauth":{{"accessToken":"tok-{n}","expiresAt":{ends}}}}}"#)).unwrap();
        rows.push(format!(
            r#"{{"name":"{tag}{n}","email":"{tag}{n}@example","status":"allowed","utilization_5h":null,"utilization_7d":0.3,
               "reset_5h":null,"reset_7d":{renews},"collected_at":"{at}","model_limits":[{{"label":"Fable","utilization":0.99,"reset":{renews}}}]}}"#
        ));
    }
    let feed = marspot::cc_usage::own_feed_path();
    std::fs::create_dir_all(feed.parent().unwrap()).unwrap();
    std::fs::write(feed, format!(r#"{{"generated_at":"{at}","accounts":[{}]}}"#, rows.join(","))).unwrap();
    (dir, env)
}

/// A container helper on its parent pane's model, which no account has
/// left, starts on the ordinary pick; the same model named by the
/// caller is refused.
#[test]
fn container_helper_on_an_inherited_model_that_fits_nowhere_falls_back() {
    let (_dir, _env) = spent_home("cim");
    let until = || Instant::now() + Duration::from_secs(20);
    let named = login::pick(AgentKind::Claude, None, Some(MODEL), Want::new(Credits::Held, 0.5, true), 30, until());
    let Err(r) = named else { panic!("a named model no account has left was taken") };
    assert_eq!(r.code, ErrorCode::NoAccount, "{}", r.message);
    let (a, l, _) = login::pick(AgentKind::Claude, None, Some(MODEL), Want::new(Credits::Held, 0.5, false), 30, until()).unwrap_or_else(|r| panic!("the filled-in model did not fall back: {}", r.message));
    assert!([1, 2].contains(&a.n), "{}", a.n);
    assert!(l.expires_at().is_some(), "its login is handed on");
}

/// A container helper is given a stop on its model's reading as a host
/// helper is: the planner's where it asks for none, its own where it
/// does, and on an account it names, only its own.
#[test]
fn container_helper_gets_the_stop_a_host_helper_would() {
    let (_dir, _env) = spent_home("cst");
    let until = || Instant::now() + Duration::from_secs(20);
    let plain = "claude-opus-4-7";
    let pick = |asked, stop_at| login::pick(AgentKind::Claude, asked, Some(plain), Want { stop_at, ..Want::new(Credits::Held, 0.5, true) }, 30, until());
    let (_, _, planned) = pick(None, None).unwrap_or_else(|r| panic!("{}", r.message));
    assert!(planned.at.is_some_and(|s| s > 0.0 && s <= 0.95) && !planned.held, "{planned:?}");
    let (_, _, own) = pick(None, Some(0.6)).unwrap_or_else(|r| panic!("{}", r.message));
    assert_eq!(own.at, Some(0.6));
    let (a, _, on_named) = pick(Some(2), Some(0.6)).unwrap_or_else(|r| panic!("{}", r.message));
    assert_eq!((a.n, on_named.at), (2, Some(0.6)));
    let (_, _, none) = pick(Some(2), None).unwrap_or_else(|r| panic!("{}", r.message));
    assert_eq!(none.at, None);
}
