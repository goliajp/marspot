//! One account's login over the passes of a process without the app:
//! refused, removed, run out, or behind a keychain that cannot be read.

use super::*;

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
        AccountUsage { profile: 1, label: "P1".into(), open: true, read_at: self.now - 600, windows: vec![], refused_at, missed_at: None }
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

impl Refusing {
    /// The keychain is `body` from now on.
    fn keychain(&self, body: &str) {
        script(&self.security, &format!("#!/bin/sh\n{body}\n"));
    }

    fn logout(&self) {
        std::fs::remove_file(self.t.0.join("home/.claude-profile-1/.credentials.json")).unwrap();
    }

    /// The row after a pass over `row` every [`due_at`] from `from` on,
    /// `n` of them.
    fn passes(&self, mut row: AccountUsage, from: i64, n: usize, limits: Limits) -> AccountUsage {
        let mut at = from;
        for _ in 0..n {
            row = self.pass(row, at, limits, &mut no_wait).0;
            at = due_at(at);
        }
        row
    }
}

#[test]
fn a_keychain_that_cannot_be_read_shuts_nothing_however_often() {
    let r = Refusing::new("unreadable");
    r.logout();
    let short = Limits { login: Duration::from_millis(300), ..SHORT };
    for (body, limits) in [("exec sleep 60", short), ("exit 36", SHORT)] {
        r.keychain(body);
        let row = r.passes(r.row(None), r.now, 3, limits);
        assert_eq!((row.open, row.refused_at, row.missed_at), (true, None, None), "{body}");
        // nor after a refusal, which it does not settle
        let refused = r.now - 60;
        let row = r.passes(r.row(Some(refused)), r.now, 3, limits);
        assert_eq!((row.open, row.refused_at, row.missed_at), (true, Some(refused), None), "{body}");
    }
    assert_eq!(calls(&r.t.0), 0);
}

#[test]
fn a_login_stored_no_more_shuts_the_row_at_the_second_pass_in_a_row() {
    let r = Refusing::new("removed");
    r.logout();
    let once = r.passes(r.row(None), r.now, 1, SHORT);
    assert!(once.open && once.missed_at.is_some_and(|at| (r.now..r.now + 15).contains(&at)), "{once:?}");
    let twice = r.passes(once.clone(), due_at(r.now), 1, SHORT);
    assert_eq!((twice.open, twice.missed_at), (false, None));

    // a look that could not read comes between: not in a row
    r.keychain("exit 36");
    let between = r.passes(once, due_at(r.now), 1, SHORT);
    r.keychain("exit 44");
    let again = r.passes(between, due_at(due_at(r.now)), 1, SHORT);
    assert!(again.open && again.missed_at.is_some(), "{again:?}");
}

#[test]
fn a_login_refused_and_removed_before_the_second_look_is_shut_by_the_next_pass() {
    let r = Refusing::new("refused-removed");
    let logout = &mut |_| {
        r.logout();
        true
    };
    let (row, asked) = r.pass(r.row(None), r.now, Limits::DEFAULT, logout);
    assert!(row.open && row.refused_at.is_some() && row.missed_at.is_some() && asked == 1, "{row:?}");
    assert!(!r.passes(row, due_at(r.now), 1, SHORT).open);
}

#[test]
fn a_token_that_ran_out_shuts_nothing() {
    let r = Refusing::new("ran-out");
    account(&r.t.0.join("home"), 1, Some(r.now - 60));
    let row = r.passes(r.row(None), r.now, 3, SHORT);
    assert_eq!((row.open, row.refused_at, row.missed_at), (true, None, None));
    assert_eq!(calls(&r.t.0), 0, "it is not sent");
}

/// The clock was set back an hour after a refusal, and nothing answers.
#[test]
fn a_doubt_dated_ahead_is_waited_for_in_one_pass_at_most() {
    let r = Refusing::new("ahead");
    r.logout();
    r.keychain("exit 36");
    let mut waited = 0;
    let mut row = r.row(Some(r.now + 3_600));
    for at in [r.now, r.now + 300, r.now + 600] {
        row = r.pass(row, at, Limits::DEFAULT, &mut |_| {
            waited += 1;
            true
        }).0;
    }
    assert!(waited <= 1, "{waited}");
    assert!(row.open && row.refused_at.is_some_and(|at| (r.now..r.now + 60).contains(&at)), "{row:?}");
}

/// One with no row was never read: it uses an API key, or keeps its
/// login elsewhere.
#[test]
fn an_account_that_never_had_a_stored_login_is_not_shut() {
    let r = Refusing::new("never");
    r.logout();
    let mut before = Readings { agent: Agent::Claude, read_at: r.now, accounts: vec![] };
    for at in [r.now, r.now + 780, r.now + 1_560] {
        let pass = || pass(&r.t.0.join("home"), &r.t.0.join("waits"), Some(&before), at, SHORT, &mut no_wait);
        before = crate::seams::with_keychain(r.security.clone(), pass);
        assert_eq!(before.accounts, [], "nothing to shut");
    }
    // a row without a time of any read says no more
    let row = r.passes(AccountUsage { read_at: 0, ..r.row(None) }, r.now, 3, SHORT);
    assert_eq!((row.open, row.missed_at), (true, None));
}

#[test]
fn a_leftover_file_refused_while_the_keychain_is_locked_shuts_nothing() {
    let r = Refusing::new("leftover");
    r.keychain("exit 36");
    let row = r.passes(r.row(None), r.now, 4, SHORT);
    assert!(row.open && row.refused_at.is_some() && calls(&r.t.0) == 4, "{row:?}");
    // the keychain opens, and has none: the file's is the stored one
    r.keychain("exit 44");
    let row = AccountUsage { refused_at: Some(r.now), ..row };
    assert!(!r.pass(row, r.now + 300, SHORT, &mut no_wait).0.open);
}
