use super::*;

const NOW: i64 = 1_794_290_114;

/// A body as the endpoint returned it on 2026-08-01, with the older
/// spellings of the same windows that are not to be read.
const BODY: &str = r#"{
  "five_hour": {"utilization": 6.0, "resets_at": "2026-08-01T00:20:00+00:00"},
  "seven_day": {"utilization": 62.0, "resets_at": "2026-08-02T05:00:00+00:00"},
  "seven_day_opus": null,
  "seven_day_breakdown": {"claude_code": 0.9},
  "extra_usage": {"is_enabled": false, "user_disabled": true, "credits_ever_enabled": true},
  "limits": [
    {"kind": "session", "percent": 6, "severity": "normal", "resets_at": "2026-08-01T00:20:00+00:00", "scope": null, "is_active": false},
    {"kind": "weekly_all", "percent": 62, "severity": "normal", "resets_at": "2026-08-02T05:00:00.123456Z", "scope": null, "is_active": false},
    {"kind": "weekly_scoped", "percent": 82, "severity": "warning", "resets_at": "2026-08-02T05:00:00+00:00",
     "scope": {"model": {"id": null, "display_name": "Fable"}}, "is_active": true},
    {"kind": "something_new", "percent": 99, "resets_at": null}
  ],
  "spend": {"enabled": false, "percent": 25, "used": {"amount_minor": 5000, "currency": "USD", "exponent": 2},
            "limit": {"amount_minor": 20000, "currency": "USD"}}
}"#;

#[test]
fn a_profiles_keychain_entry_is_named_after_a_digest_of_its_path() {
    let home = Path::new("/Users/x");
    assert_eq!(keychain_service(&home.join(".claude"), home), "Claude Code-credentials");
    // printf '%s' /Users/x/.claude-profile-2 | shasum -a 256
    //   73ef4ed71fd07226940bbd796f72b1088bd0f49ba944cc4afa4e9b7b6a89f641
    assert_eq!(
        keychain_service(&home.join(".claude-profile-2"), home),
        "Claude Code-credentials-73ef4ed7"
    );
}

#[test]
fn a_usage_body_becomes_the_5h_7d_and_per_model_windows() {
    let r = parse_usage(BODY, NOW).expect("a body with limits");
    let five = r.five_hour.expect("session is the 5h window");
    assert_eq!((five.util, five.reset, five.seen), (0.06, Some(1_785_543_600), NOW));
    assert_eq!((five.severity.as_deref(), five.is_active), (Some("normal"), Some(false)));
    let seven = r.seven_day.expect("weekly_all is the 7d window");
    assert_eq!((seven.util, seven.reset), (0.62, Some(1_785_646_800)));
    assert_eq!(r.models.len(), 1, "a kind nobody knows is not a window");
    let fable = &r.models[0];
    assert_eq!((fable.label.as_str(), fable.minutes), ("Fable", 10_080));
    assert_eq!((fable.window.util, fable.window.reset), (0.82, Some(1_785_646_800)));
    assert_eq!((fable.window.severity.as_deref(), fable.window.is_active), (Some("warning"), Some(true)));
    assert!(!r.limit_reached);
}

/// The same body for an account that is not held to the 5h window:
/// no `session` item.
fn body_without_session() -> String {
    let session = BODY.lines().find(|l| l.contains(r#""kind": "session""#)).expect("the session item");
    BODY.replace(session, "")
}

#[test]
fn the_5h_window_is_the_session_item_and_nothing_else() {
    let r = parse_usage(&body_without_session(), NOW).expect("a body with limits");
    assert_eq!(r.five_hour, None, "the older `five_hour` spelling beside it is not a reading");
    assert_eq!(r.seven_day.map(|w| w.util), Some(0.62));

    // not started: listed at 0 with no reset, which is a reading
    let idle = r#"{"limits":[{"kind":"session","percent":0,"resets_at":null}]}"#;
    assert_eq!(parse_usage(idle, NOW).unwrap().five_hour, Some(Window::new(0.0, None, NOW)));
}

#[test]
fn the_feed_carries_the_5h_fields_only_while_the_endpoint_lists_a_session() {
    let fields = |a: &Account| {
        let body = super::super::feed::render(std::slice::from_ref(a), NOW);
        let row = &marspot::cc_usage::parse(&body).expect("one row").accounts[0];
        (body.contains(r#""utilization_5h":null"#), row.util_5h, row.reset_5h)
    };
    let mut account = Account { email: "a@b".into(), ..Account::default() };
    let mut waits = Waits::default();
    apply(&mut account, &mut waits, outcome(Some(&answer(200, None, BODY)), NOW), NOW);
    assert_eq!(fields(&account), (false, Some(0.06), Some(1_785_543_600)));

    // a pass that read nothing keeps what was read
    apply(&mut account, &mut waits, Outcome::Nothing, NOW + 300);
    assert_eq!(fields(&account).1, Some(0.06));

    // the endpoint stops listing it: null at once, not the old number
    let later = NOW + 600;
    apply(&mut account, &mut waits, outcome(Some(&answer(200, None, &body_without_session())), later), later);
    assert_eq!(fields(&account), (true, None, None));
    assert_eq!(account.seven_day.as_ref().map(|w| w.util), Some(0.62));

    // listed but not started: 0 with no reset
    let idle = r#"{"limits":[{"kind":"session","percent":0,"resets_at":null}]}"#;
    apply(&mut account, &mut waits, outcome(Some(&answer(200, None, idle)), later), later);
    assert_eq!(fields(&account), (false, Some(0.0), None));
}

#[test]
fn spend_and_extra_usage_become_credits() {
    let c = parse_usage(BODY, NOW).unwrap().credits.expect("credits");
    assert_eq!(c.enabled, Some(false), "extra_usage.is_enabled comes first");
    assert_eq!((c.used, c.limit, c.balance), (Some(50.0), Some(200.0), Some(150.0)));
    assert_eq!(c.utilization, Some(0.25));
    assert_eq!(c.disabled_reason.as_deref(), Some("user_disabled"));
    assert_eq!(c.unlimited, None);

    let never = r#"{"limits":[],"extra_usage":{"credits_ever_enabled":false},
        "spend":{"enabled":true,"used":{"amount_minor":1234,"exponent":3},"limit":null}}"#;
    let c = parse_usage(never, NOW).unwrap().credits.unwrap();
    assert_eq!(c.enabled, Some(true), "spend.enabled when extra_usage does not say");
    assert_eq!((c.used, c.limit, c.balance), (Some(1.234), None, None));
    assert_eq!(c.disabled_reason.as_deref(), Some("never_enabled"));

    let said = r#"{"limits":[],"spend":{"disabled_reason":"out_of_credits"},
        "extra_usage":{"disabled_reason":"other","user_disabled":true}}"#;
    let c = parse_usage(said, NOW).unwrap().credits.unwrap();
    assert_eq!(c.disabled_reason.as_deref(), Some("out_of_credits"), "spend's reason comes first");
    assert_eq!(parse_usage(r#"{"limits":[]}"#, NOW).unwrap().credits, None);
}

#[test]
fn a_body_without_limits_is_no_reading() {
    assert_eq!(parse_usage(r#"{"five_hour":{"utilization":1.0}}"#, NOW), None);
    assert_eq!(parse_usage(r#"{"limits":null}"#, NOW), None);
    assert_eq!(parse_usage("<html>", NOW), None);
}

#[test]
fn a_login_is_read_from_the_keychain_json() {
    let text = r#"{"claudeAiOauth":{"accessToken":"tok","refreshToken":"r","expiresAt":1794290115000,
        "scopes":["user:inference"],"subscriptionType":"max","rateLimitTier":"default_claude_max_20x"}}
"#;
    let login = parse_login(text).expect("a login");
    assert_eq!(login.token, "tok");
    assert_eq!(login.tier.as_deref(), Some("default_claude_max_20x"));
    assert!(!login.expired(NOW), "one second left");
    assert!(login.expired(NOW + 1), "a token at its expiry is not sent");
    assert!(parse_login(r#"{"mcpOAuth":{}}"#).is_none());
    assert!(parse_login("").is_none());
}

fn answer(status: u16, retry_after: Option<i64>, body: &str) -> Response {
    Response { status, retry_after, body: body.into() }
}

#[test]
fn each_status_is_read_for_what_it_says_about_the_account() {
    assert!(matches!(outcome(Some(&answer(200, None, BODY)), NOW), Outcome::Read(_)));
    assert_eq!(outcome(Some(&answer(200, None, "{}")), NOW), Outcome::Nothing);
    assert_eq!(outcome(Some(&answer(429, Some(120), "")), NOW), Outcome::Wait(NOW + 120));
    assert_eq!(outcome(Some(&answer(429, None, "")), NOW), Outcome::Wait(NOW + 300));
    assert_eq!(outcome(Some(&answer(401, None, "")), NOW), Outcome::AuthError);
    assert_eq!(outcome(Some(&answer(403, None, "")), NOW), Outcome::AuthError);
    assert_eq!(outcome(Some(&answer(500, None, BODY)), NOW), Outcome::Nothing);
    assert_eq!(outcome(None, NOW), Outcome::Nothing);
}

#[test]
fn a_429_keeps_the_endpoint_uncalled_until_it_said_and_across_a_restart() {
    let mut account = Account { email: "a@b".into(), ..Account::default() };
    let mut waits = Waits::default();
    assert!(!waits.until("a@b", NOW).is_some());
    apply(&mut account, &mut waits, Outcome::Wait(NOW + 120), NOW);
    assert!(waits.until("a@b", NOW + 119).is_some());
    assert!(!waits.until("a@b", NOW + 120).is_some());
    assert!(!waits.until("c@d", NOW).is_some(), "the refusal was this account's");
    assert!(!account.has_reading() && !account.auth_error, "a refusal says nothing about the account");

    let mut reloaded = Waits::parse(&waits.to_json());
    assert_eq!(reloaded, waits);
    assert!(reloaded.until("a@b", NOW + 119).is_some());
    reloaded.prune(NOW + 120);
    assert_eq!(reloaded.to_json(), "{}");
    assert_eq!(Waits::parse("not json"), Waits::default());
}

#[test]
fn an_auth_failure_marks_the_account_until_it_reads_again() {
    let mut account = Account { email: "a@b".into(), ..Account::default() };
    let mut waits = Waits::default();
    apply(&mut account, &mut waits, outcome(Some(&answer(200, None, BODY)), NOW), NOW);
    assert_eq!(account.status(), "allowed");
    apply(&mut account, &mut waits, Outcome::AuthError, NOW + 300);
    assert_eq!(account.status(), "auth_error");
    assert_eq!(account.seven_day.as_ref().map(|w| w.util), Some(0.62), "its last numbers stay");
    apply(&mut account, &mut waits, Outcome::Nothing, NOW + 600);
    assert_eq!(account.status(), "auth_error");
    apply(&mut account, &mut waits, outcome(Some(&answer(200, None, BODY)), NOW + 900), NOW + 900);
    assert_eq!(account.status(), "allowed");
}

fn login_as(dir: &Path, email: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let config = format!("{{\n  \"oauthAccount\": {{\n    \"emailAddress\": \"{email}\"\n  }}\n}}\n");
    std::fs::write(dir.join(".claude.json"), config).unwrap();
}

#[test]
fn config_dirs_are_listed_once_per_account_and_named_after_the_profile() {
    let home = marspot_term::test_env::TempDir::new("usage-claude-dirs");
    let home = home.path();
    login_as(&home.join(".claude-profile-2"), "two@x");
    login_as(&home.join(".claude-profile-1"), "one@x");
    std::fs::create_dir_all(home.join(".claude-profile-3")).unwrap();
    login_as(&home.join(".claude"), "one@x");
    let got: Vec<(String, String)> = config_dirs(home).into_iter().map(|d| (d.name, d.email)).collect();
    let want = [("Claude 1", "one@x"), ("Claude 2", "two@x")].map(|(n, e)| (n.to_string(), e.to_string()));
    assert_eq!(got, want, "a profile with no login is skipped; ~/.claude repeats profile 1");

    login_as(&home.join(".claude"), "zero@x");
    let dirs = config_dirs(home);
    assert_eq!(dirs.len(), 3);
    assert_eq!(
        dirs[2],
        ConfigDir { name: "Claude".into(), path: home.join(".claude"), email: "zero@x".into(), account_id: None }
    );

    // the CLI's default layout: the config sits beside the directory
    std::fs::remove_file(home.join(".claude/.claude.json")).unwrap();
    login_as(home, "beside@x");
    assert_eq!(config_dirs(home)[2].email, "beside@x");
}

/// The id is read from the same text as the address, inside the
/// account object only.
#[test]
fn the_account_id_is_the_uuid_inside_the_account_object() {
    let config = "{\n  \"oauthAccount\": {\n    \"accountUuid\": \"0b0b-1111\",\n    \"emailAddress\": \"a@b\"\n  }\n}\n";
    assert_eq!(account_id_in(config).as_deref(), Some("0b0b-1111"));
    let elsewhere = "{\"oauthAccount\": {\"emailAddress\": \"a@b\"}, \"other\": {\"accountUuid\": \"not-this\"}}";
    assert_eq!(account_id_in(elsewhere), None);
    assert_eq!(account_id_in("{\"oauthAccount\": {\"accountUuid\": null, \"x\": \"y\"}}"), None);
    assert_eq!(account_id_in("{\"oauthAccount\": {\"accountUuid\": \"\"}}"), None);

    let home = marspot_term::test_env::TempDir::new("usage-claude-id");
    let dir = home.join(".claude-profile-1");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(".claude.json"), config).unwrap();
    let dirs = config_dirs(home.path());
    assert_eq!((dirs[0].email.as_str(), dirs[0].account_id.as_deref()), ("a@b", Some("0b0b-1111")));
}

/// A held row is found by the provider's id, then by address, then,
/// when it came back without an address, by name.
#[test]
fn a_held_account_is_found_by_id_then_address_then_name() {
    let dir = ConfigDir { name: "Claude 2".into(), path: PathBuf::new(), email: "a@b".into(), account_id: Some("id-a".into()) };
    let held = |name: &str, email: &str, id: Option<&str>| Account {
        name: name.into(),
        email: email.into(),
        account_id: id.map(str::to_string),
        ..Account::default()
    };
    let rows = [held("Claude 1", "", Some("id-a")), held("Claude 3", "a@b", None)];
    assert_eq!(held_for(&rows, &dir), Some(0), "the id wins, whatever the name");
    let rows = [held("Claude 1", "c@d", Some("id-c")), held("Claude 3", "a@b", None)];
    assert_eq!(held_for(&rows, &dir), Some(1));
    let rows = [held("Claude 1", "", None), held("Claude 2", "", None)];
    assert_eq!(held_for(&rows, &dir), Some(1), "a row without an address is matched by its name");
    let rows = [held("Claude 2", "c@d", None)];
    assert_eq!(held_for(&rows, &dir), None, "another account's row under the same name is not this one");
}

/// A row found by id or by name takes the address its config has now,
/// so the address file and the readers that match by address find it.
#[test]
fn a_held_row_takes_the_current_address() {
    let dir = ConfigDir { name: "Claude 2".into(), path: PathBuf::new(), email: "a@b".into(), account_id: Some("id-a".into()) };
    for (email, id) in [("", None), ("old@b", Some("id-a"))] {
        let mut row = Account { name: "Claude 2".into(), email: email.into(), account_id: id.map(str::to_string), ..Account::default() };
        adopt(&mut row, &dir);
        assert_eq!((row.name.as_str(), row.email.as_str(), row.account_id.as_deref()), ("Claude 2", "a@b", Some("id-a")));
    }
}
