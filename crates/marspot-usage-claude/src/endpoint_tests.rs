use super::*;

/// The login is read twice, before the request and after its refusal.
/// The first read takes most of the time the keychain is given and the
/// second never answers: both together take no longer than that.
#[test]
fn the_login_read_again_after_a_refusal_is_held_to_the_time_the_first_left() {
    let t = std::env::temp_dir().join(format!("usage-claude-ask-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&t);
    std::fs::create_dir_all(t.join("home")).unwrap();
    let script = |name: &str, body: String| {
        let at = t.join(name);
        std::fs::write(&at, body).unwrap();
        std::fs::set_permissions(&at, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        at
    };
    let login = r#"{"claudeAiOauth":{"accessToken":"tok-1"}}"#;
    let read = t.join("read");
    let security = format!("#!/bin/sh\n[ -f '{r}' ] && exec sleep 60\ntouch '{r}'\nsleep 2\necho '{login}'\n", r = read.display());
    let security = script("security", security);
    let curl = script("curl", "#!/bin/sh\ncat > /dev/null\nprintf 'HTTP/2 401 \\r\\n\\r\\n{}\\n401'\n".into());
    let dir = ConfigDir { path: t.join("home/.claude-profile-1"), name: "Claude 1".into(), profile: 1, email: "1@x".into(), account_id: None };

    let within = Duration::from_millis(3_500);
    let started = Instant::now();
    let ask = || ask(&dir, &t.join("home"), &Waits::default(), 1_794_290_114, within);
    let asked = crate::seams::with_curl(curl, || crate::seams::with_keychain(security, ask));
    let took = started.elapsed();
    assert_eq!(asked.got, Ok(Outcome::AuthError { http: 401, current: false }), "not known to be the stored one");
    assert!(took < Duration::from_secs(5), "{took:?}");
    let _ = std::fs::remove_dir_all(&t);
}
