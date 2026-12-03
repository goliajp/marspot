//! Readings taken up through stand-ins for curl and the keychain: what
//! one pass writes, and two processes racing on stale readings, of
//! which exactly one reads.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use super::*;

const BODY: &str = r#"{"limits":[
 {"kind":"session","percent":6,"resets_at":"2026-11-15T08:20:00+00:00"},
 {"kind":"weekly_all","percent":62,"resets_at":"2026-11-19T05:00:00Z"},
 {"kind":"weekly_scoped","percent":82,"resets_at":"2026-11-19T05:00:00+00:00","scope":{"model":{"display_name":"Fable"}}}]}"#;

struct Tmp(PathBuf);

impl Tmp {
    fn new(name: &str) -> Tmp {
        let p = std::env::temp_dir().join(format!("usage-claude-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Tmp(p)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn script(at: &Path, body: &str) -> PathBuf {
    std::fs::write(at, body).unwrap();
    let mut p = std::fs::metadata(at).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut p, 0o755);
    std::fs::set_permissions(at, p).unwrap();
    at.to_path_buf()
}

/// Account `n` logged in as `n@x` with token `tok-<n>`, when `ends`.
fn account(home: &Path, n: u8, ends: Option<i64>) {
    let dir = home.join(format!(".claude-profile-{n}"));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(".claude.json"), format!("{{\"oauthAccount\": {{\"emailAddress\": \"{n}@x\"}}}}")).unwrap();
    if let Some(ends) = ends {
        let login = format!(r#"{{"claudeAiOauth":{{"accessToken":"tok-{n}","expiresAt":{}}}}}"#, ends * 1000);
        std::fs::write(dir.join(".credentials.json"), login).unwrap();
    }
}

/// A home under `t`, stand-ins that answer tok-1 with `BODY` and tok-2
/// with a 429, each call written down in `t/calls` after `delay`.
fn world(t: &Path, delay: &str) -> (PathBuf, PathBuf, PathBuf) {
    let home = t.join("home");
    let now = marspot_accounts::unix_now();
    account(&home, 1, Some(now + 3_600));
    account(&home, 2, Some(now + 3_600));
    account(&home, 3, None);
    std::fs::write(t.join("body"), BODY).unwrap();
    let curl = format!(
        "#!/bin/sh\nc=$(cat)\necho x >> '{calls}'\nsleep {delay}\ncase \"$c\" in\n\
         *'Bearer tok-1\"'*) printf 'HTTP/2 200 \\r\\n\\r\\n'; cat '{body}'; printf '\\n200' ;;\n\
         *'Bearer tok-2\"'*) printf 'HTTP/2 429 \\r\\nretry-after: 120\\r\\n\\r\\n{{}}\\n429' ;;\n\
         *) exit 7 ;;\nesac\n",
        calls = t.join("calls").display(),
        body = t.join("body").display(),
    );
    let curl = script(&t.join("curl"), &curl);
    let security = script(&t.join("security"), "#!/bin/sh\nexit 44\n");
    (home, curl, security)
}

fn calls(t: &Path) -> usize {
    std::fs::read_to_string(t.join("calls")).map_or(0, |s| s.lines().count())
}

fn stale(dir: &Dir, now: i64) {
    dir.create().unwrap();
    let old = AccountUsage { profile: 3, label: "P3".into(), open: true, read_at: now - 3_000, windows: vec![] };
    usage::write(dir, &Readings { agent: Agent::Claude, read_at: now - STALE_S, accounts: vec![old] }).unwrap();
}

#[test]
fn a_pass_writes_each_read_account_and_keeps_the_rest_as_they_were() {
    let t = Tmp::new("pass");
    let (home, curl, security) = world(&t.0, "0");
    let dir = Dir::at(t.0.join("accounts"));
    let now = marspot_accounts::unix_now();
    stale(&dir, now);

    let got = crate::seams::with_curl(curl, || crate::seams::with_keychain(security, || poll_if_due(&dir, &home, now)));
    assert_eq!(got.unwrap(), Polled::Read(2));
    let r = usage::read(&dir, Agent::Claude).unwrap().unwrap();
    assert_eq!(r.read_at, now);
    let p1 = &r.accounts[0];
    assert_eq!((p1.profile, p1.open, p1.read_at), (1, true, now));
    assert_eq!(p1.window("week").map(|w| (w.used, w.resets_at)), Some((0.62, Some(1_795_064_400))));
    assert_eq!(p1.window(FABLE_WINDOW).map(|w| w.used), Some(0.82));
    assert_eq!(r.accounts.iter().map(|a| a.profile).collect::<Vec<_>>(), [1, 3], "P2 was refused and had no row; P3 has no login");
    assert_eq!((r.accounts[1].open, r.accounts[1].read_at), (false, now - 3_000), "kept as it was, and shut");
    assert_eq!(calls(&t.0), 2, "the account without a login was not asked");
    let waits = std::fs::read_to_string(waits_file(&dir)).unwrap();
    assert_eq!(waits, format!(r#"{{"2@x":{}}}"#, now + 120));

    assert_eq!(poll_if_due(&dir, &home, now + 1).unwrap(), Polled::Fresh, "not due again until near the stale mark");
    assert_eq!(next_due(&dir).unwrap(), now + STALE_S - MARGIN_S);
    let held = FileLock::poll(&dir).unwrap().unwrap();
    assert_eq!(poll_if_due(&dir, &home, now + STALE_S).unwrap(), Polled::Held);
    drop(held);
    assert_eq!(calls(&t.0), 2);
}

#[test]
fn a_full_window_or_a_refusal_shuts_the_row_and_no_week_gives_none() {
    let mut r = crate::endpoint::parse_usage(BODY, 100).unwrap();
    assert!(row_of(1, &r).unwrap().open);
    r.limit_reached = true;
    assert!(!row_of(1, &r).unwrap().open);
    r.limit_reached = false;
    r.models[0].window.util = 1.0;
    assert!(!row_of(1, &r).unwrap().open);
    r.seven_day = None;
    assert_eq!(row_of(1, &r), None);
}

const CHILD_ENV: &str = "USAGE_CLAUDE_RACE_DIR";

/// One racer: waits for the start, then polls once and writes what it
/// did.  Run only by the race below.
#[test]
#[ignore]
fn race_child() {
    let Some(t) = std::env::var_os(CHILD_ENV).map(PathBuf::from) else { return };
    let until = Instant::now() + Duration::from_secs(20);
    while !t.join("go").exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(2));
    }
    crate::arm_process(t.join("curl"), t.join("security"));
    let got = poll_if_due(&Dir::at(t.join("accounts")), &t.join("home"), marspot_accounts::unix_now());
    std::fs::write(t.join(format!("did-{}", std::process::id())), format!("{got:?}")).unwrap();
}

#[test]
fn two_processes_on_stale_readings_read_them_once() {
    let t = Tmp::new("race");
    world(&t.0, "1");
    let dir = Dir::at(t.0.join("accounts"));
    stale(&dir, marspot_accounts::unix_now());
    let exe = std::env::current_exe().unwrap();
    let racer = || {
        Command::new(&exe)
            .args(["shared::tests::race_child", "--exact", "--ignored", "--test-threads", "1"])
            .env(CHILD_ENV, &t.0)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    };
    let mut kids = [racer(), racer()];
    std::fs::write(t.0.join("go"), "").unwrap();
    for k in &mut kids {
        assert!(k.wait().unwrap().success());
    }
    let mut did: Vec<String> = std::fs::read_dir(&t.0)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("did-"))
        .map(|e| std::fs::read_to_string(e.path()).unwrap())
        .collect();
    did.sort();
    assert_eq!(did.len(), 2, "{did:?}");
    assert!(did.contains(&"Ok(Read(2))".to_string()), "{did:?}");
    assert!(did.iter().filter(|d| *d == "Ok(Read(2))").count() == 1, "one read: {did:?}");
    assert!(did.iter().any(|d| d == "Ok(Held)" || d == "Ok(Fresh)"), "{did:?}");
    assert_eq!(calls(&t.0), 2, "one pass: one request per logged-in account");
}

#[test]
fn a_keychain_that_never_answers_holds_the_poll_lock_no_longer_than_the_pass() {
    let t = Tmp::new("locked");
    let (home, curl, _) = world(&t.0, "0");
    // a locked keychain asks on the screen and does not return; each
    // read writes its pid so the test sees it ended
    let pids = t.0.join("security-pids");
    let security = script(&t.0.join("security-hangs"), &format!("#!/bin/sh\necho $$ >> '{}'\nexec sleep 600\n", pids.display()));
    for n in 1..=2 {
        std::fs::remove_file(home.join(format!(".claude-profile-{n}/.credentials.json"))).unwrap();
    }
    let dir = Dir::at(t.0.join("accounts"));
    let now = marspot_accounts::unix_now();
    stale(&dir, now);
    let limits = Limits { login: Duration::from_millis(300), pass: Duration::from_millis(500) };

    let started = Instant::now();
    let got = crate::seams::with_curl(curl, || crate::seams::with_keychain(security, || poll_if_due_within(&dir, &home, now, limits)));
    assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    assert_eq!(got.unwrap(), Polled::Read(1), "only the row it had: P3, kept");
    let r = usage::read(&dir, Agent::Claude).unwrap().unwrap();
    assert_eq!((r.accounts[0].profile, r.accounts[0].read_at), (3, now - 3_000));
    assert_eq!(calls(&t.0), 0, "no login was read, so nothing was asked");
    let asked = std::fs::read_to_string(&pids).unwrap();
    assert!((1..=2).contains(&asked.lines().count()), "the pass stopped asking at its limit: {asked}");
    for pid in asked.lines() {
        let pid: i32 = pid.trim().parse().unwrap();
        // SAFETY: signal 0 only asks whether the process is there
        assert_ne!(unsafe { marspot_sys::kill(pid, 0) }, 0, "the keychain read {pid} was ended");
    }
    assert!(FileLock::poll(&dir).unwrap().is_some(), "the poll lock was let go");
}

/// P1 open in the readings before, its token refused; what `between`
/// does happens before the second look.  P1's row after the pass, and
/// the requests it took.
fn refused_once(name: &str, limits: Limits, between: impl Fn(&Path)) -> (AccountUsage, usize) {
    let t = Tmp::new(name);
    let home = t.0.join("home");
    let now = marspot_accounts::unix_now();
    account(&home, 1, Some(now + 3_600));
    std::fs::write(t.0.join("body"), BODY).unwrap();
    let curl = format!(
        "#!/bin/sh\nc=$(cat)\necho x >> '{calls}'\ncase \"$c\" in\n\
         *'Bearer tok-new\"'*) printf 'HTTP/2 200 \\r\\n\\r\\n'; cat '{body}'; printf '\\n200' ;;\n\
         *) printf 'HTTP/2 401 \\r\\n\\r\\n{{}}\\n401' ;;\nesac\n",
        calls = t.0.join("calls").display(),
        body = t.0.join("body").display(),
    );
    let curl = script(&t.0.join("curl"), &curl);
    let security = script(&t.0.join("security"), "#!/bin/sh\nexit 44\n");
    let row = AccountUsage { profile: 1, label: "P1".into(), open: true, read_at: now - 600, windows: vec![] };
    let before = Readings { agent: Agent::Claude, read_at: now - 600, accounts: vec![row] };
    let pass = || pass_with(&home, &t.0.join("waits"), Some(&before), now, limits, |_| between(&home));
    let got = crate::seams::with_curl(curl, || crate::seams::with_keychain(security, pass));
    (got.accounts[0].clone(), calls(&t.0))
}

#[test]
fn a_row_is_shut_by_the_second_refusal_of_its_login_not_the_first() {
    let (row, asked) = refused_once("twice", Limits::DEFAULT, |_| {});
    assert_eq!((row.open, asked), (false, 2));

    let renewed = |home: &Path| {
        let login = format!(r#"{{"claudeAiOauth":{{"accessToken":"tok-new","expiresAt":{}}}}}"#, (marspot_accounts::unix_now() + 28_800) * 1000);
        std::fs::write(home.join(".claude-profile-1/.credentials.json"), login).unwrap();
    };
    let (row, asked) = refused_once("renewed", Limits::DEFAULT, renewed);
    assert_eq!((row.open, asked, row.window("week").map(|w| w.used)), (true, 2, Some(0.62)));

    let short = Limits { pass: Duration::from_secs(15), ..Limits::DEFAULT };
    let (row, asked) = refused_once("short", short, |_| panic!("no time for a second look"));
    assert_eq!((row.open, asked), (true, 1), "one refusal alone shuts nothing");
}
