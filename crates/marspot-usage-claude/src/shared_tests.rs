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

/// For a pass in which no login is refused.
fn no_wait(_: Duration) -> bool {
    panic!("nothing is in doubt")
}

fn calls(t: &Path) -> usize {
    std::fs::read_to_string(t.join("calls")).map_or(0, |s| s.lines().count())
}

fn stale(dir: &Dir, now: i64) {
    dir.create().unwrap();
    let old = AccountUsage { profile: 3, label: "P3".into(), open: true, read_at: now - 3_000, windows: vec![], refused_at: None };
    usage::write(dir, &Readings { agent: Agent::Claude, read_at: now - STALE_S, accounts: vec![old] }).unwrap();
}

#[test]
fn a_pass_writes_each_read_account_and_keeps_the_rest_as_they_were() {
    let t = Tmp::new("pass");
    let (home, curl, security) = world(&t.0, "0");
    let dir = Dir::at(t.0.join("accounts"));
    let now = marspot_accounts::unix_now();
    stale(&dir, now);

    let got = crate::seams::with_curl(curl, || crate::seams::with_keychain(security, || poll_if_due(&dir, &home, now, &mut no_wait)));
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

    assert_eq!(poll_if_due(&dir, &home, now + 1, &mut no_wait).unwrap(), Polled::Fresh, "not due again until near the stale mark");
    assert_eq!(next_due(&dir).unwrap(), now + STALE_S - MARGIN_S);
    let held = FileLock::poll(&dir).unwrap().unwrap();
    assert_eq!(poll_if_due(&dir, &home, now + STALE_S, &mut no_wait).unwrap(), Polled::Held);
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
    let got = poll_if_due(&Dir::at(t.join("accounts")), &t.join("home"), marspot_accounts::unix_now(), &mut no_wait);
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
    let got = crate::seams::with_curl(curl, || crate::seams::with_keychain(security, || poll_if_due_within(&dir, &home, now, limits, &mut no_wait)));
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

/// P1 logged in with a token that is refused; `tok-new` would be read.
struct Refusing {
    t: Tmp,
    now: i64,
    curl: PathBuf,
    security: PathBuf,
}

impl Refusing {
    fn new(name: &str) -> Refusing {
        let t = Tmp::new(name);
        let now = marspot_accounts::unix_now();
        account(&t.0.join("home"), 1, Some(now + 3_600));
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
        Refusing { now, curl, security, t }
    }

    fn renew(&self) {
        let login = format!(r#"{{"claudeAiOauth":{{"accessToken":"tok-new","expiresAt":{}}}}}"#, (self.now + 28_800) * 1000);
        std::fs::write(self.t.0.join("home/.claude-profile-1/.credentials.json"), login).unwrap();
    }

    /// P1 as the passes before left it: open, its login refused at
    /// `refused_at` if ever.
    fn row(&self, refused_at: Option<i64>) -> AccountUsage {
        AccountUsage { profile: 1, label: "P1".into(), open: true, read_at: self.now - 600, windows: vec![], refused_at }
    }

    /// P1's row after a pass over `row` at `now`, and the requests that
    /// took.  `wait` stands for the time before the second look.
    fn pass(&self, row: AccountUsage, now: i64, limits: Limits, wait: &mut Wait) -> (AccountUsage, usize) {
        let before = Readings { agent: Agent::Claude, read_at: row.read_at, accounts: vec![row] };
        let had = calls(&self.t.0);
        let pass = || pass(&self.t.0.join("home"), &self.t.0.join("waits"), Some(&before), now, limits, wait);
        let got = crate::seams::with_curl(self.curl.clone(), || crate::seams::with_keychain(self.security.clone(), pass));
        (got.accounts[0].clone(), calls(&self.t.0) - had)
    }
}

/// Too short for a second look.
const SHORT: Limits = Limits { pass: Duration::from_secs(15), ..Limits::DEFAULT };

#[test]
fn a_row_is_shut_by_the_second_refusal_of_its_login_not_the_first() {
    let r = Refusing::new("twice");
    let (row, asked) = r.pass(r.row(None), r.now, Limits::DEFAULT, &mut |_| true);
    assert_eq!((row.open, row.refused_at, asked), (false, None, 2));

    let r = Refusing::new("renewed");
    let renew = &mut |_| {
        r.renew();
        true
    };
    let (row, asked) = r.pass(r.row(None), r.now, Limits::DEFAULT, renew);
    assert_eq!((row.open, row.refused_at, asked, row.window("week").map(|w| w.used)), (true, None, 2, Some(0.62)));
}

/// A pass whose refusals all come too late for a second look, one after
/// another: the next pass is the second look.
#[test]
fn a_refusal_with_no_time_for_a_second_look_is_settled_by_the_next_pass() {
    let r = Refusing::new("late");
    let (row, asked) = r.pass(r.row(None), r.now, SHORT, &mut no_wait);
    assert!(row.open && asked == 1, "one refusal alone shuts nothing");
    assert!(row.refused_at.is_some_and(|at| (r.now..r.now + 15).contains(&at)), "{row:?}");
    let next = due_at(r.now);
    let (shut, asked) = r.pass(row.clone(), next, SHORT, &mut no_wait);
    assert_eq!((shut.open, shut.refused_at, asked), (false, None, 1));

    r.renew();
    let (read, _) = r.pass(row, next, SHORT, &mut no_wait);
    assert_eq!((read.open, read.refused_at), (true, None), "answered: the doubt is over");
}

#[test]
fn a_doubt_too_old_to_be_the_first_refusal_starts_again() {
    let r = Refusing::new("old-doubt");
    let (row, _) = r.pass(r.row(Some(r.now - crate::auth::DOUBT_STANDS_S - 60)), r.now, SHORT, &mut no_wait);
    assert!(row.open && row.refused_at.is_some_and(|at| at >= r.now), "{row:?}");
}

#[test]
fn a_pass_told_to_end_takes_no_second_look_and_keeps_the_doubt() {
    let r = Refusing::new("closing");
    let mut waited = 0;
    let (row, asked) = r.pass(r.row(None), r.now, Limits::DEFAULT, &mut |_| {
        waited += 1;
        false
    });
    assert_eq!((waited, asked, row.open, row.refused_at.is_some()), (1, 1, true, true));
}
