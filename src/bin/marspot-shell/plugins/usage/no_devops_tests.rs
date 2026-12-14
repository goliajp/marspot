//! marspot's readings come from its own collector alone: on a machine
//! without devops its feeds are written and read, and on one where
//! devops keeps feeds of its own fresh, those are never read, taken
//! from, compared with or logged about.

use super::*;
use marspot_peer::control::AccountPickArgs;
use marspot_term::test_env::{EnvGuard, TempDir};

/// 2026-11-27 17:20 UTC.
const NOW: i64 = 1_795_800_000;

const CODEX_FEED: &str = include_str!("fixtures/codex-feed.json");

fn claude_resets_feed(generated: i64) -> String {
    format!(
        r#"{{"generated_at":"{}","accounts":[{{"name":"Claude 3","resets":{{"observed_at":"2026-11-27T01:00:00Z","source":"web_usage",
           "grants":[{{"ref":"claude:3:g1","kind":"claude_fable","left":1,"total":1,"ends_at":1796500000}}]}}}}]}}"#,
        iso_utc(generated)
    )
}

/// What devops would write under `home`, fresh at `now`.
fn plant_devops(home: &Path, claude: &str, codex: &str) {
    let dir = home.join(".local/state/devops");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("claude-usage.json"), claude).unwrap();
    std::fs::write(dir.join("codex-usage.json"), codex).unwrap();
}

#[test]
fn without_devops_marspot_collects_reads_its_own_feeds_and_says_so_once() {
    let dir = TempDir::new("usage-no-devops");
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut env = EnvGuard::new();
    env.set("HOME", &home).set("MARSPOT_STATE_DIR", dir.join("state"));
    let log = crate::test_log::open();

    let mut c = Collector::new(cc_usage::own_feed_path(), cc_usage::own_codex_feed_path());
    let started = std::time::Instant::now();
    for n in 0..3 {
        c.pass(&home, NOW + n * 300);
    }
    // a tenth of the shortest wait a pass may hold: one request or app-server left to time out fails it
    let http_wait = Duration::from_secs(http::TIMEOUT_SECS.parse().unwrap());
    let bound = http_wait.min(codex::ANSWER_WITHIN) / 10;
    assert!(started.elapsed() < bound, "three passes waited on nothing: {:?} >= {bound:?}", started.elapsed());

    for own in [cc_usage::own_feed_path(), cc_usage::own_codex_feed_path()] {
        let body = std::fs::read_to_string(&own).expect("marspot wrote its own feed");
        assert!(body.contains(&format!(r#""generated_at":"{}""#, iso_utc(NOW + 600))), "the last pass wrote it: {body}");
    }
    assert!(!home.join(".local/state/devops").exists(), "nothing is made where devops would write");

    let text = std::fs::read_to_string(&log).unwrap();
    let said: Vec<&str> = text.lines().filter(|l| l.contains("\tusage.collector\t")).collect();
    assert_eq!(said.len(), 2, "one line per provider, not one per pass: {said:#?}");
    assert!(said.iter().all(|l| l.ends_with("by=marspot")), "{said:#?}");
    let warned: Vec<&str> = text.lines().filter(|l| matches!(l.split('\t').nth(2), Some("WARN" | "ERROR"))).collect();
    assert!(warned.is_empty(), "{warned:#?}");
    assert!(crate::test_log::devops_lines(&text).is_empty(), "{text}");
}

/// A fresh devops feed carrying stored resets is no source of resets:
/// neither while it is fresh nor once it is stale.
#[test]
fn a_devops_feed_is_no_source_of_resets_fresh_or_stale() {
    let dir = TempDir::new("usage-devops-resets");
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut env = EnvGuard::new();
    env.set("HOME", &home).set("MARSPOT_STATE_DIR", dir.join("state"));
    let log = crate::test_log::open();
    plant_devops(&home, &claude_resets_feed(NOW - 60), CODEX_FEED);
    let mut c = Collector::new(cc_usage::own_feed_path(), cc_usage::own_codex_feed_path());

    c.pass(&home, NOW);
    assert!(c.resets.store().last().is_empty(), "{:?}", c.resets.store().last());
    plant_devops(&home, &claude_resets_feed(NOW + 240), CODEX_FEED);
    c.pass(&home, NOW + 300);
    assert!(c.resets.store().last().is_empty(), "{:?}", c.resets.store().last());
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(crate::test_log::devops_lines(&text).is_empty(), "{text}");
}

/// One feed row: `name`/`email`, the week used, refused at 100%.
fn row(name: &str, email: &str, week: f64, now: i64) -> String {
    let status = if week >= 1.0 { "rejected" } else { "allowed" };
    format!(
        r#"{{"name":"{name}","email":"{email}","status":"{status}","utilization_5h":null,"utilization_7d":{week},"reset_5h":null,
           "reset_7d":{},"collected_at":"{}","model_limits":[]}}"#,
        now + 50 * 3600,
        iso_utc(now)
    )
}

fn feed(rows: &[String], now: i64) -> String {
    format!(r#"{{"generated_at":"{}","accounts":[{}]}}"#, iso_utc(now), rows.join(","))
}

/// Two Claude and two Codex profiles under `home`; marspot's own feeds
/// give profile 1 room and profile 2 none, a fresh devops feed the
/// other way round.
fn two_ways(home: &Path, now: i64) {
    for n in 1u8..=2 {
        let profile = home.join(format!(".claude-profile-{n}"));
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(profile.join(".claude.json"), format!(r#"{{"oauthAccount":{{"emailAddress":"own{n}@example"}}}}"#)).unwrap();
        let ends = (now + 10 * 3600) * 1000;
        std::fs::write(profile.join(".credentials.json"), format!(r#"{{"claudeAiOauth":{{"accessToken":"tok-{n}","expiresAt":{ends}}}}}"#)).unwrap();
        let codex = home.join(format!(".codex-profile-{n}"));
        std::fs::create_dir_all(&codex).unwrap();
        std::fs::write(codex.join("config.toml"), "model = \"gpt-6-astra\"\n").unwrap();
        super::login_read::signed_in::fixture::log_in(crate::plugins::handoff::Agent::Codex, &codex, &format!("cx{n}"));
    }
    let claude = |name: &str, a: f64, b: f64| feed(&[row(&format!("{name} 1"), "own1@example", a, now), row(&format!("{name} 2"), "own2@example", b, now)], now);
    let codex = |a: f64, b: f64| feed(&[row("Codex 1", "cx1@example", a, now), row("Codex 2", "cx2@example", b, now)], now);
    for (path, body) in [(cc_usage::own_feed_path(), claude("own", 0.1, 1.0)), (cc_usage::own_codex_feed_path(), codex(0.1, 1.0))] {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }
    plant_devops(home, &claude("devops", 1.0, 0.05), &codex(1.0, 0.05));
}

/// With a fresh devops feed beside marspot's own, every reading the
/// shell acts on is marspot's: the accounts panel's and the
/// allocation's feed, the helpers' allowance and the runs' pick.
#[test]
fn with_a_fresh_devops_feed_every_reading_is_marspots_own() {
    let dir = TempDir::new("usage-own-only");
    let home = dir.join("home");
    let mut env = EnvGuard::new();
    env.set("HOME", &home).set("MARSPOT_STATE_DIR", dir.join("state"));
    let log = crate::test_log::open();
    let now = crate::plugins::claudecode::rooms::unix_now();
    two_ways(&home, now);
    // the rows carry no wallet: a run whose credits are held would be refused on every account
    marspot::settings::set_for_thread(marspot::settings::parse("sched.credits = last-chosen\n"));

    // the panel and the Claude allocation read `cc_usage::read`, the Codex allocation the same file
    let names: Vec<String> = cc_usage::read().expect("own feed").accounts.into_iter().map(|a| a.name).collect();
    assert_eq!(names, ["own 1", "own 2"]);
    let weeks: Vec<Option<f64>> = cc_usage::read_codex().expect("own codex feed").accounts.iter().map(|a| a.windows.iter().find(|w| w.label == "astra").and_then(|w| w.util)).collect();
    assert_eq!(weeks, [Some(0.1), Some(1.0)]);

    for agent in ["claude", "codex"] {
        let model = if agent == "codex" { "gpt-6-astra" } else { "claude-opus-4-7" };
        let args = AccountPickArgs { agent: agent.into(), model: model.into(), stop_at: None, batch: None, ppid: None };
        let picked = for_runs::pick(&args).unwrap_or_else(|r| panic!("{agent}: {}", r.message));
        assert_eq!(picked.get("profile").and_then(marspot_peer::json::Value::i64), Some(1), "{agent}: {}", picked.to_json());
        assert_eq!(picked.get("week_used").and_then(marspot_peer::json::Value::i64), Some(10), "{agent}: {}", picked.to_json());
    }
    let text = std::fs::read_to_string(&log).unwrap();
    let allowance: Vec<&str> = text.lines().filter(|l| l.contains("\thelpers.allowance\t")).collect();
    assert!(!allowance.is_empty(), "{text}");
    assert!(allowance.iter().all(|l| l.contains("fit [P1 at 10%") && !l.contains("fit [P2")), "{allowance:#?}");
    assert!(crate::test_log::devops_lines(&text).is_empty(), "{text}");
}
