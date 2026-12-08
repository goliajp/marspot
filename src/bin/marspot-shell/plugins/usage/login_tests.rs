use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use marspot_peer::control::b64;
use marspot_peer::json::{self, Value};
use marspot_term::test_env::{EnvGuard, TempDir};

use super::super::feed::{self, iso_utc, Account};
use super::super::{feed_load, login_read};
use super::Login;

/// 2026-11-27 17:20 UTC.
const NOW: i64 = 1_795_800_000;
/// In every stand-in token, so a token that leaks is found by it.
const MARK: &str = "TOKEN-MARK-7f3a91";

/// A JWT, unsigned, that ends at `exp`.
fn jwt(exp: i64) -> String {
    let url = |s: &str| b64::encode(s.as_bytes()).replace('+', "-").replace('/', "_").trim_end_matches('=').to_string();
    format!("{}.{}.{MARK}", url(r#"{"alg":"none"}"#), url(&format!(r#"{{"exp":{exp},"sub":"{MARK}"}}"#)))
}

fn write(path: &Path, body: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

fn kimi_creds(refresh_exp: i64) -> String {
    format!(r#"{{"access_token":"{MARK}-a","refresh_token":"{}","expires_at":{},"expires_in":900,"scope":"x","token_type":"Bearer"}}"#, jwt(refresh_exp), NOW + 600)
}

fn codex_auth(access_exp: i64) -> String {
    format!(
        r#"{{"auth_mode":"chatgpt","OPENAI_API_KEY":null,"tokens":{{"id_token":"{}","access_token":"{}","refresh_token":"{MARK}-r","account_id":"acct-1"}},"last_refresh":"2026-11-24T22:45:12.038985Z"}}"#,
        jwt(NOW),
        jwt(access_exp)
    )
}

fn gemini_creds() -> String {
    format!(r#"{{"access_token":"{MARK}-a","refresh_token":"{MARK}-r","expiry_date":{},"token_type":"Bearer"}}"#, (NOW + 3_000) * 1000)
}

/// A stand-in `claude` that says where it was asked about and answers
/// as `claude auth status --json` does, with a token-like field too.
fn stand_in_claude(bin_dir: &Path, asked: &Path, expires: &str) {
    let script = format!(
        "#!/bin/sh\necho \"$*|$CLAUDE_CONFIG_DIR\" >> '{}'\nprintf '%s' '{{\"loggedIn\":true,\"authMethod\":\"claude.ai\",\"loginExpiresAt\":\"{expires}\",\"email\":\"a@example.jp\",\"accessToken\":\"{MARK}\"}}'\n",
        asked.display()
    );
    let bin = bin_dir.join("claude");
    write(&bin, &script);
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn row_of(a: &Account) -> Value {
    let body = feed::render_rows(std::iter::once(a), NOW);
    json::parse(&body).unwrap().get("accounts").unwrap().arr()[0].clone()
}

#[test]
fn a_login_object_has_every_field_null_until_known_and_reads_back() {
    let unknown = row_of(&Account { name: "Codex 1".into(), ..Account::default() });
    let l = unknown.get("login").expect("every row has one");
    for key in ["expires_at", "access_expires_at", "last_refresh", "logged_in", "read_at"] {
        assert_eq!(l.get(key), Some(&Value::Null), "{key}");
    }
    let login = Login {
        expires_at: Some(NOW + 3 * 86_400),
        access_expires_at: Some(NOW + 900),
        last_refresh: Some(NOW - 86_400),
        logged_in: Some(false),
        read_at: Some(NOW),
        stored_at: Some(NOW - 60),
    };
    assert_eq!(l.get("stored_at"), None, "written only when known");
    let a = Account { name: "Kimi 1".into(), login: login.clone(), ..Account::default() };
    let row = row_of(&a);
    assert_eq!(row.at(&["login", "expires_at"]).and_then(Value::str), Some(iso_utc(NOW + 3 * 86_400).as_str()));
    assert_eq!(row.at(&["login", "logged_in"]), Some(&Value::from(false)));
    let back = feed_load::load(&feed::render_rows(std::iter::once(&a), NOW));
    assert_eq!(back[0].login, login);
    assert_eq!(Login::of_row(&json::parse(r#"{"name":"x"}"#).unwrap()), Login::default(), "a row from before");
}

#[test]
fn kimi_reads_when_its_refresh_token_ends() {
    let dir = TempDir::new("login-kimi");
    let file = dir.join("credentials/kimi-code.json");
    assert_eq!(login_read::kimi(&file, NOW).logged_in, Some(false), "no file is no login");
    write(&file, &kimi_creds(NOW + 30 * 86_400));
    let l = login_read::kimi(&file, NOW);
    assert_eq!((l.expires_at, l.access_expires_at, l.logged_in, l.read_at), (Some(NOW + 30 * 86_400), Some(NOW + 600), Some(true), Some(NOW)));
    assert!(l.last_refresh.is_some(), "when the file was written");
    write(&file, r#"{"access_token":"","refresh_token":"","expires_at":0}"#);
    let out = login_read::kimi(&file, NOW);
    assert_eq!((out.expires_at, out.access_expires_at, out.logged_in), (None, None, Some(false)), "signed out");
}

#[test]
fn codex_reads_its_access_token_and_last_refresh_and_no_deadline() {
    let dir = TempDir::new("login-codex");
    let home = dir.join("codex");
    std::fs::create_dir_all(&home).unwrap();
    assert_eq!(login_read::codex(&home, NOW).logged_in, Some(false));
    write(&home.join("auth.json"), &codex_auth(NOW + 10 * 86_400));
    let l = login_read::codex(&home, NOW);
    assert_eq!(l.expires_at, None, "codex's refresh token carries no date");
    assert_eq!(l.access_expires_at, Some(NOW + 10 * 86_400));
    assert_eq!(l.last_refresh, marspot::cc_usage::parse_iso_utc("2026-11-24T22:45:12Z".into()));
    assert_eq!(l.logged_in, Some(true));
    write(&home.join("auth.json"), r#"{"auth_mode":"apikey","OPENAI_API_KEY":"sk-x","tokens":null}"#);
    assert_eq!(login_read::codex(&home, NOW).logged_in, Some(true), "an API key does not run out");
}

#[test]
fn gemini_reads_its_file_and_does_not_take_no_file_for_no_login() {
    let dir = TempDir::new("login-gemini");
    let config = dir.join(".gemini");
    let none = login_read::gemini(&config, NOW);
    assert_eq!((none.logged_in, none.read_at), (None, Some(NOW)), "the login may be in the keychain");
    write(&config.join("oauth_creds.json"), &gemini_creds());
    let l = login_read::gemini(&config, NOW);
    assert_eq!((l.expires_at, l.access_expires_at, l.logged_in), (None, Some(NOW + 3_000), Some(true)));
    assert!(l.last_refresh.is_some());
}

#[test]
fn claude_status_answers_are_read_for_the_limit_and_nothing_else() {
    let at = marspot::cc_usage::parse_iso_utc("2026-12-08T12:04:00Z".into());
    let text = r#"{"loggedIn":true,"loginExpiresAt":"2026-12-08T12:04:00.000Z","email":"a@b"}"#;
    assert_eq!(login_read::parse_claude_status(text), Some((at, Some(true))));
    let ms = r#"{"loggedIn":false,"loginExpiresAt":1796731440000}"#;
    assert_eq!(login_read::parse_claude_status(ms), Some((Some(1_796_731_440), Some(false))));
    assert_eq!(login_read::parse_claude_status(r#"{"loggedIn":true}"#), Some((None, Some(true))));
    assert_eq!(login_read::parse_claude_status("Not logged in"), None);
}

#[test]
fn the_claude_cli_is_found_on_path_or_where_its_installer_puts_it() {
    let dir = TempDir::new("login-claude-cli");
    let (bin, home) = (dir.join("bin"), dir.join("home"));
    std::fs::create_dir_all(&home).unwrap();
    assert_eq!(login_read::claude_cli(Some(bin.as_os_str()), &home), None);
    stand_in_claude(&home.join(".local/bin"), &dir.join("asked"), "x");
    assert_eq!(login_read::claude_cli(None, &home), Some(home.join(".local/bin/claude")));
    stand_in_claude(&bin, &dir.join("asked"), "x");
    assert_eq!(login_read::claude_cli(Some(bin.as_os_str()), &home), Some(bin.join("claude")));
}

#[test]
fn claude_status_is_asked_at_most_once_an_hour_per_profile() {
    let dir = TempDir::new("login-claude-hourly");
    let (bin, home, asked) = (dir.join("bin"), dir.join("home"), dir.join("asked"));
    let profile = home.join(".claude-profile-6");
    std::fs::create_dir_all(&profile).unwrap();
    stand_in_claude(&bin, &asked, "2026-12-02T13:31:00.000Z");
    let cli = bin.join("claude");
    let mut login = Login::default();
    login_read::claude(Some(&cli), &profile, &home, "Claude 6", &mut login, NOW, later());
    assert_eq!(login.expires_at, marspot::cc_usage::parse_iso_utc("2026-12-02T13:31:00Z".into()));
    assert_eq!((login.logged_in, login.read_at), (Some(true), Some(NOW)));
    let lines = || std::fs::read_to_string(&asked).unwrap().lines().map(str::to_string).collect::<Vec<_>>();
    assert_eq!(lines(), [format!("auth status --json|{}", profile.display())]);

    login_read::claude(Some(&cli), &profile, &home, "Claude 6", &mut login, NOW + 600, later());
    // the answer forgotten, the time it was asked is not
    login.read_at = None;
    login_read::claude(Some(&cli), &profile, &home, "Claude 6", &mut login, NOW + 1_200, later());
    assert_eq!(lines().len(), 1, "within the hour nothing more is asked");
    login_read::claude(Some(&cli), &profile, &home, "Claude 6", &mut login, NOW + 3_600, later());
    assert_eq!((lines().len(), login.read_at), (2, Some(NOW + 3_600)));
}

/// A pass's deadline for the `claude` calls, far enough off to not matter.
fn later() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

#[test]
fn the_default_claude_directory_is_asked_without_an_inherited_variable() {
    let dir = TempDir::new("login-claude-default");
    let (bin, home, asked) = (dir.join("bin"), dir.join("home"), dir.join("asked"));
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    stand_in_claude(&bin, &asked, "2026-12-02T13:31:00.000Z");
    let mut env = EnvGuard::new();
    env.set("CLAUDE_CONFIG_DIR", home.join(".claude-profile-3"));
    let mut login = Login::default();
    login_read::claude(Some(&bin.join("claude")), &home.join(".claude"), &home, "Claude 1", &mut login, NOW, later());
    assert_eq!(std::fs::read_to_string(&asked).unwrap(), "auth status --json|\n");
    assert_eq!(login.logged_in, Some(true));
}

/// A key or token in the shell's own environment logs no directory in.
#[test]
fn claude_is_asked_without_the_shells_keys() {
    let dir = TempDir::new("login-claude-env");
    let (bin, home) = (dir.join("bin"), dir.join("home"));
    let profile = home.join(".claude-profile-7");
    std::fs::create_dir_all(&profile).unwrap();
    let script = "#!/bin/sh\nif [ -n \"$ANTHROPIC_API_KEY$ANTHROPIC_AUTH_TOKEN$CLAUDE_CODE_OAUTH_TOKEN\" ]; then in=true; else in=false; fi\nprintf '{\"loggedIn\":%s}' \"$in\"\n";
    write(&bin.join("claude"), script);
    std::fs::set_permissions(bin.join("claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut env = EnvGuard::new();
    env.set("ANTHROPIC_API_KEY", "k");
    env.set("ANTHROPIC_AUTH_TOKEN", "t");
    env.set("CLAUDE_CODE_OAUTH_TOKEN", "o");
    let mut login = Login::default();
    login_read::claude(Some(&bin.join("claude")), &profile, &home, "Claude 7", &mut login, NOW, later());
    assert_eq!(login.logged_in, Some(false));
}

/// A `claude` that does not answer holds the pass up no longer than its
/// deadline, and nothing more is asked once it has come.
#[test]
fn the_claude_calls_of_a_pass_end_at_its_deadline() {
    let dir = TempDir::new("login-claude-slow");
    let (bin, home, asked) = (dir.join("bin"), dir.join("home"), dir.join("asked"));
    let script = format!("#!/bin/sh\necho \"$CLAUDE_CONFIG_DIR\" >> '{}'\nsleep 30\n", asked.display());
    write(&bin.join("claude"), &script);
    std::fs::set_permissions(bin.join("claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let start = Instant::now();
    let until = start + Duration::from_secs(1);
    for n in [4, 5] {
        let profile = home.join(format!(".claude-profile-{n}"));
        std::fs::create_dir_all(&profile).unwrap();
        let mut login = Login::default();
        login_read::claude(Some(&bin.join("claude")), &profile, &home, "Claude", &mut login, NOW, until);
        assert_eq!(login.read_at, None, "no answer");
    }
    assert!(start.elapsed() < Duration::from_secs(10), "{:?}", start.elapsed());
    let lines = std::fs::read_to_string(&asked).unwrap();
    assert_eq!(lines.lines().count(), 1, "the second is left for the next pass: {lines}");
}

/// A pass over stand-in homes of all four agents: their dates reach
/// the feeds, and no byte of any token reaches a feed, any other file
/// the collector writes, or the log.
#[test]
fn no_token_reaches_a_feed_a_file_or_the_log() {
    let dir = TempDir::new("login-no-token");
    let (home, state, bin) = (dir.join("home"), dir.join("state"), dir.join("bin"));
    let mut env = EnvGuard::new();
    // a kimi API no token is sent to, and only the stand-in claude
    env.set("HOME", &home).set("MARSPOT_STATE_DIR", &state).set("KIMI_CODE_BASE_URL", "http://not-sent.invalid");
    env.set("PATH", format!("{}:/usr/bin:/bin", bin.display()));
    let log = crate::test_log::open();

    let claude = home.join(".claude-profile-6");
    write(&claude.join(".claude.json"), r#"{"oauthAccount":{"accountUuid":"u-6","emailAddress":"six@example.jp"}}"#);
    let expired = format!(r#"{{"claudeAiOauth":{{"accessToken":"{MARK}","refreshToken":"{MARK}","expiresAt":{}}}}}"#, (NOW - 60) * 1000);
    write(&claude.join(".credentials.json"), &expired);
    stand_in_claude(&bin, &dir.join("asked"), "2026-12-02T13:31:00.000Z");
    write(&home.join(".kimi-code-profile-1/credentials/kimi-code.json"), &kimi_creds(NOW + 2 * 86_400));
    write(&home.join(".codex-profile-2/auth.json"), &codex_auth(NOW + 86_400));
    write(&home.join(".gemini-profile-3/.gemini/oauth_creds.json"), &gemini_creds());

    let mut c = super::super::Collector::new(marspot::cc_usage::own_feed_path(), marspot::cc_usage::own_codex_feed_path());
    c.pass(&home, NOW);

    let usage = marspot::cc_usage::own_feed_path().parent().unwrap().to_path_buf();
    let feed_of = |name: &str| std::fs::read_to_string(usage.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert!(feed_of("claude-usage.json").contains(&format!(r#""expires_at":"{}""#, iso_utc(1_796_218_260))));
    assert!(feed_of("kimi-usage.json").contains(&format!(r#""expires_at":"{}""#, iso_utc(NOW + 2 * 86_400))));
    assert!(feed_of("codex-usage.json").contains(r#""last_refresh":"2026-11-24T22:45:12+00:00""#));
    assert!(feed_of("gemini-usage.json").contains(&format!(r#""access_expires_at":"{}""#, iso_utc(NOW + 3_000))));

    let mut checked = 0;
    let mut stack = vec![state.clone()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
                continue;
            }
            let bytes = std::fs::read(&p).unwrap();
            assert!(!String::from_utf8_lossy(&bytes).contains(MARK), "a token in {}", p.display());
            checked += 1;
        }
    }
    let text = std::fs::read_to_string(&log).unwrap();
    assert!(text.contains("\tusage.login.read\t") && text.contains("expires=2026-12-02"), "the read is logged, by date: {text}");
    assert!(!text.contains(MARK), "the log holds no token");
    let read: Vec<&str> = text.lines().filter(|l| l.contains("\tusage.login.read\t")).collect();
    assert!(read.iter().all(|l| !l.contains("13:31")), "only the date: {read:#?}");
    assert!(checked >= 5 && log.starts_with(&state), "feeds and the log were looked at: {checked}");
}
