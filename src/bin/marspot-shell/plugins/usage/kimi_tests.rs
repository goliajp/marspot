use super::*;

const NOW: i64 = 1_794_290_114;

/// The shape kimi 2.5.3 reads out of `/usages`, with made-up
/// figures: two more windows and a wallet this does not use.
const BODY: &str = r#"{
  "usages": {
    "limit_5h": {"used_ratio": 0.37, "reset_time": "2026-11-10T08:00:00Z"},
    "limit_7d": {"used_ratio": "0.82", "reset_time": "2026-11-14T00:00:00.250+08:00"},
    "limit_month_total": {"used_ratio": 0.5},
    "limit_month_code": {"used_ratio": 0.1, "reset_time": ""}
  },
  "boosterWallet": {"balance": {"type": "BOOSTER", "amount": 5000000, "amountLeft": "2500000"}}
}"#;

#[test]
fn container_login_is_never_read_through_a_link_or_a_pipe() {
    let dir = std::env::temp_dir().join(format!("marspot-kimi-login-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (real, file) = (dir.join("real"), dir.join("kimi-code.json"));
    let body = r#"{"access_token":"t","expires_at":9}"#;
    std::fs::write(&real, body).unwrap();
    let state = |file: &Path| {
        let (tx, rx) = marspot_chan::channel();
        let at = file.to_path_buf();
        // a read that waits for the pipe's other end never ends
        std::thread::spawn(move || tx.send(Kimi::default().poll("http://127.0.0.1:1", &at, &mut Account::default(), &mut Waits::default(), NOW)));
        rx.recv_timeout(std::time::Duration::from_secs(5))
    };
    assert_eq!(state(&real), Ok(State::TokenExpired));
    std::os::unix::fs::symlink(&real, &file).unwrap();
    assert_eq!(state(&file), Ok(State::NoLogin), "a link");
    std::fs::remove_file(&file).unwrap();
    assert!(std::process::Command::new("/usr/bin/mkfifo").arg(&file).status().unwrap().success());
    assert_eq!(state(&file), Ok(State::NoLogin), "a pipe");
    std::fs::remove_file(&file).unwrap();
    std::fs::write(&file, format!("{body}{}", " ".repeat(MAX_LOGIN as usize))).unwrap();
    assert_eq!(plain_file::read(&file, MAX_LOGIN).unwrap().0.len() as u64, MAX_LOGIN, "cut");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_usage_body_becomes_the_five_hour_and_seven_day_windows() {
    let r = parse_usage(BODY, NOW).unwrap();
    assert_eq!(r.five_hour, Some(Window::new(0.37, Some(1_794_297_600), NOW)));
    // midnight at +08:00 is 16:00 the day before
    assert_eq!(r.seven_day, Some(Window::new(0.82, Some(1_794_585_600), NOW)));
    assert!(r.models.is_empty() && !r.limit_reached);
}

#[test]
fn a_usage_body_with_a_monthly_window_and_a_wallet_keeps_both() {
    let body = include_str!("../kimi/fixtures/usages-month-spent.json");
    let r = parse_usage(body, NOW).unwrap();
    assert_eq!(r.month, Some(Window::new(1.0, Some(1_796_083_200), NOW)), "the month is spent until 2026-12-01");
    let c = r.credits.as_ref().expect("the wallet");
    assert_eq!((c.balance, c.limit), (Some(2_500_000.0), Some(5_000_000.0)));
    let r = parse_usage(BODY, NOW).unwrap();
    assert_eq!(r.month, Some(Window::new(0.5, None, NOW)));
    // through the feed and back, as a restart reads it
    let mut a = Account { name: "Kimi 2".into(), ..Account::default() };
    a.absorb(parse_usage(body, NOW).unwrap(), NOW);
    let text = super::super::feed::render(std::slice::from_ref(&a), NOW);
    assert_eq!(super::super::feed_load::load(&text), vec![a]);
    let row = &marspot::cc_usage::parse(&text).unwrap().accounts[0];
    assert_eq!(row.status, "allowed", "the month does not change what today's choices read");
}

#[test]
fn a_window_may_be_missing_over_full_or_already_over() {
    let only_week = r#"{"usages":{"limit_7d":{"used_ratio":1.25}}}"#;
    let r = parse_usage(only_week, NOW).unwrap();
    assert_eq!((r.five_hour, r.seven_day), (None, Some(Window::new(1.0, None, NOW))), "a ratio past full is full");

    let past = r#"{"usages":{"limit_5h":{"used_ratio":0.9,"reset_time":"2026-11-10T00:00:00Z"},"limit_7d":{"used_ratio":-0.1}}}"#;
    let r = parse_usage(past, NOW).unwrap();
    assert_eq!(r.five_hour.as_ref().and_then(|w| w.reset), Some(1_794_268_800), "kept as the service gave it");
    assert_eq!(r.seven_day.map(|w| w.util), Some(0.0));
    let mut account = Account::default();
    account.absorb(parse_usage(past, NOW).unwrap(), NOW);
    account.expire(NOW + 16 * 60);
    assert!(account.five_hour.is_none() && account.seven_day.is_some(), "a figure about a period that ended is dropped");

    for nothing in [
        r#"{"usages":{}}"#,
        r#"{"usages":{"limit_5h":{"reset_time":"2026-11-10T08:00:00Z"}}}"#,
        r#"{"usages":{"limit_5h":{"used_ratio":"lots"},"limit_7d":{"used_ratio":null}}}"#,
        r#"{"usages":{"limit_month_total":{"used_ratio":0.5}}}"#,
        r#"{"error":{"message":"no"}}"#,
        "[]",
        "not json",
    ] {
        assert_eq!(parse_usage(nothing, NOW), None, "{nothing}");
    }
}

#[test]
fn an_account_is_named_by_its_address_or_else_its_nickname() {
    let me = r#"{"user_id":"u_123","nickname":"moonwalker","status":"USER_STATUS_NORMAL","user_level":30,"email":"ada@example.jp","phone":{"country_code":"86","number":"176****0000"}}"#;
    assert_eq!(parse_label(me).as_deref(), Some("ada@example.jp"));
    assert_eq!(parse_label(&me.replace(r#""email":"ada@example.jp","#, "")).as_deref(), Some("moonwalker"));
    assert_eq!(parse_label(r#"{"user_id":"u_123","nickname":""}"#), None);
    assert_eq!(parse_label(r#"{"nickname":"moonwalker"}"#), None, "kimi reads a body without a user id as malformed");
    assert_eq!(parse_label(r#"{"user_id":"u_123","nickname":"a\nb"}"#), None);
}

#[test]
fn a_token_is_sent_only_while_it_has_not_run_out() {
    let login = |expires_at: i64| parse_login(&format!(r#"{{"access_token":"tok-1","refresh_token":"r","expires_at":{expires_at},"scope":"","token_type":"Bearer","expires_in":900}}"#));
    assert_eq!(state_of(login(NOW + 600).as_ref(), false, NOW), State::Collecting);
    assert_eq!(state_of(login(NOW + SPARE_SECS).as_ref(), false, NOW), State::TokenExpired, "about to run out");
    assert_eq!(state_of(login(NOW - 3_000).as_ref(), false, NOW), State::TokenExpired);
    assert_eq!(state_of(login(NOW - 3_000).as_ref(), true, NOW), State::TokenExpired);
    assert_eq!(state_of(login(NOW + 600).as_ref(), true, NOW), State::Refused, "this very file was turned down");
    assert_eq!(state_of(None, false, NOW), State::NoLogin);
    // a login kimi has signed out, and one with no expiry at all
    assert!(parse_login(r#"{"access_token":"","refresh_token":"","expires_at":0}"#).is_none());
    let undated = parse_login(r#"{"access_token":"tok-1"}"#).unwrap();
    assert_eq!(state_of(Some(&undated), false, NOW), State::TokenExpired);
    assert!(parse_login("not json").is_none());
}

#[test]
fn the_api_is_the_one_kimi_itself_would_use() {
    assert_eq!(base_url(None, None, None).as_deref(), Some(MAINLAND_BASE));
    assert_eq!(base_url(None, None, Some("global\n")).as_deref(), Some(GLOBAL_BASE));
    assert_eq!(base_url(None, None, Some("mainland-cn\n")).as_deref(), Some(MAINLAND_BASE));
    assert_eq!(base_url(None, Some("https://api.kimi.ai/coding/v1/"), Some("mainland-cn")).as_deref(), Some(GLOBAL_BASE), "the login outranks the marker");
    let local = "http://127.0.0.1:8123/coding/v1";
    assert_eq!(base_url(Some(local), Some(GLOBAL_BASE), None).as_deref(), Some(local), "the environment outranks both");
    assert!(is_local(local) && !is_local(GLOBAL_BASE) && !is_local("http://127.0.0.1.evil.test/"));
    assert_eq!(base_url(Some("http://api.kimi.test/v1"), None, None), None, "a token is not sent in the clear");

    let home = Path::new("/h/.kimi-code");
    assert_eq!(credentials(home, None), home.join("credentials/kimi-code.json"));
    assert_eq!(credentials(home, Some("oauth/kimi-code-env-0123abcd")), home.join("credentials/kimi-code-env-0123abcd.json"));
    assert_eq!(credentials(home, Some("oauth/../../etc")), home.join("credentials/etc.json"));
    assert_eq!(credentials(home, Some("oauth/a.b")), home.join("credentials/kimi-code.json"));
}

fn sign_in(home: &Path, expires_at: i64) {
    std::fs::create_dir_all(home.join("credentials")).unwrap();
    let body = format!(r#"{{"access_token":"tok-1","expires_at":{expires_at}}}"#);
    std::fs::write(home.join("credentials/kimi-code.json"), body).unwrap();
}

#[test]
fn homes_are_listed_once_and_an_expired_or_distant_account_is_not_asked() {
    let dir = marspot_term::test_env::TempDir::new("usage-kimi-homes");
    let home = std::fs::canonicalize(dir.path()).unwrap();
    assert!(homes(&home).is_empty());
    std::fs::create_dir_all(home.join(".kimi-code-profile-2")).unwrap();
    std::fs::create_dir_all(home.join(".kimi-code")).unwrap();
    let want = [
        Home { name: "Kimi 2".into(), path: home.join(".kimi-code-profile-2") },
        Home { name: "Kimi".into(), path: home.join(".kimi-code") },
    ];
    assert_eq!(homes(&home), want);
    std::fs::remove_dir(home.join(".kimi-code")).unwrap();
    std::os::unix::fs::symlink(home.join(".kimi-code-profile-2"), home.join(".kimi-code")).unwrap();
    assert_eq!(homes(&home), want[..1], "a default home that links to a profile is that profile");

    // no request leaves this test: the token has run out, and with
    // `local_only` the real service is not an address to ask
    let waits = home.join("kimi-waits.json");
    let held = vec![Account {
        name: "Kimi 2".into(),
        seven_day: Some(Window::new(0.4, Some(NOW + 3_600), NOW - 60)),
        last_read: NOW - 60,
        ..Account::default()
    }];
    let mut kimi = Kimi::default();
    sign_in(&home.join(".kimi-code-profile-2"), NOW - 1);
    let out = kimi.pass(&home, &waits, held.clone(), NOW, false);
    // read before: it is known to hold no stored resets, as kimi has none
    let none = Some(StoredResets { available: 0, nearest_expiry: None });
    assert_eq!(out[0].login.read_at, Some(NOW), "its login file is read whether or not the service is asked");
    let expired = Account { read: ReadState::TokenExpired(Renew::Pending), stored: none, login: out[0].login.clone(), ..held[0].clone() };
    assert_eq!(out, [expired], "its last numbers stay, and the feed says why it was not read");
    assert_eq!(kimi.states.get("Kimi 2"), Some(&State::TokenExpired));
    sign_in(&home.join(".kimi-code-profile-2"), NOW + 600);
    let out = kimi.pass(&home, &waits, held.clone(), NOW, true);
    let login = out[0].login.clone();
    assert_eq!(out, [Account { stored: none, login, ..held[0].clone() }], "a service it may not ask: not collected");
    assert_eq!(kimi.states.get("Kimi 2"), Some(&State::TokenExpired), "not asked, so nothing new is known");
    assert!(!waits.exists());
}

/// A kimi home logged in to another account at the same number keeps
/// nothing of the last one: the next pass starts its row afresh.  The
/// same login renewed keeps its row.
#[test]
fn a_kimi_home_logged_in_to_another_account_keeps_nothing_of_the_last_one() {
    let dir = marspot_term::test_env::TempDir::new("usage-kimi-relogin");
    let home = std::fs::canonicalize(dir.path()).unwrap();
    let profile = home.join(".kimi-code-profile-10");
    std::fs::create_dir_all(profile.join("credentials")).unwrap();
    let log_in = |sub: &str, token: &str| {
        let body = format!(r#"{{"access_token":"{token}","refresh_token":"h.{sub}.s","expires_at":{}}}"#, NOW + 600);
        std::fs::write(profile.join("credentials/kimi-code.json"), body).unwrap();
    };
    // subjects "a" and "b"
    let (a, b) = ("eyJzdWIiOiJhIn0", "eyJzdWIiOiJiIn0");
    let read = Account {
        name: "Kimi 10".into(),
        email: "a@example".into(),
        account_id: Some("u_a".into()),
        seven_day: Some(Window::new(0.9, Some(NOW + 3_600), NOW - 60)),
        last_read: NOW - 60,
        ..Account::default()
    };
    let (mut kimi, waits) = (Kimi::default(), home.join("kimi-waits.json"));
    log_in(a, "tok-1");
    let out = kimi.pass(&home, &waits, vec![read.clone()], NOW, true);
    assert_eq!(out[0].seven_day, read.seven_day, "the first login read keeps what was held");
    log_in(a, "tok-2");
    let out = kimi.pass(&home, &waits, out, NOW, true);
    assert_eq!((out[0].seven_day.clone(), out[0].email.as_str()), (read.seven_day.clone(), "a@example"), "the same login renewed");
    log_in(b, "tok-3");
    let out = kimi.pass(&home, &waits, out, NOW, true);
    assert_eq!((out[0].seven_day.clone(), out[0].email.as_str(), out[0].account_id.as_deref(), out[0].last_read), (None, "", None, 0), "another login");
    assert_eq!(out[0].name, "Kimi 10");
}

/// The login each home held survives a restart, as a hash of its
/// subject and nothing of the token: a login changed while marspot was
/// not running is seen on the first pass after, one unchanged keeps its
/// row.
#[test]
fn a_kimi_login_changed_while_marspot_was_not_running_is_seen_after_a_restart() {
    let dir = marspot_term::test_env::TempDir::new("usage-kimi-relogin-restart");
    let home = std::fs::canonicalize(dir.path()).unwrap();
    let profile = home.join(".kimi-code-profile-10");
    std::fs::create_dir_all(profile.join("credentials")).unwrap();
    let log_in = |sub: &str| {
        let body = format!(r#"{{"access_token":"tok-secret","refresh_token":"h.{sub}.s","expires_at":{}}}"#, NOW + 600);
        std::fs::write(profile.join("credentials/kimi-code.json"), body).unwrap();
    };
    let (a, b) = ("eyJzdWIiOiJhIn0", "eyJzdWIiOiJiIn0");
    let read = Account { name: "Kimi 10".into(), seven_day: Some(Window::new(0.9, Some(NOW + 3_600), NOW - 60)), last_read: NOW - 60, ..Account::default() };
    let waits = home.join("kimi-waits.json");
    log_in(a);
    let out = Kimi::default().pass(&home, &waits, vec![read.clone()], NOW, true);
    let kept = std::fs::read_to_string(home.join("kimi-logins.tsv")).unwrap();
    assert!(kept.starts_with("Kimi 10\t") && !kept.contains("tok-secret") && !kept.contains(a), "{kept}");
    // a restart on the same login keeps the row
    let out = Kimi::default().pass(&home, &waits, out, NOW, true);
    assert_eq!(out[0].seven_day, read.seven_day);
    // logged in to another account while not running: the first pass drops the row
    log_in(b);
    let out = Kimi::default().pass(&home, &waits, out, NOW, true);
    assert_eq!((out[0].seven_day.clone(), out[0].last_read), (None, 0));
}
