//! The hold past a login on an account the feed has no row for, and its
//! end at a refusal for quota met after the login.

use super::*;

fn met(at: i64, logged_out: bool, model: &str) -> quota::Refusal {
    quota::Refusal { at, model: model.into(), logged_out, window: quota::Window::Week }
}

fn meets(plugin: &mut ClaudecodePlugin, sid: u64, r: quota::Refusal) {
    plugin.last_meta.get_mut(&sid).unwrap().refused_at = Some(r);
}

/// The pane met a lost login on P1, whose row is `status`; the person
/// logged in there, done at `ended`, as another account when `other`.
fn no_row(tag: &str, sid: u64, ended: i64, status: &str, other: bool) -> (TestHome, FakeHost, ClaudecodePlugin) {
    let (home, host, mut plugin) = setup(tag, sid);
    feed(&home, tag, status, now() - 1_200);
    meets(&mut plugin, sid, met(ended - 60, true, ""));
    if other {
        let file = home.join(".claude-profile-1/.claude.json");
        let new = fs::read_to_string(&file).unwrap().replace(&format!("{tag}1@"), &format!("{tag}-new1@"));
        fs::write(&file, new).unwrap();
    }
    sweep_after_notice(&mut plugin, &host, &mut scan_reading(sid, &record(ended - 30, Some(ended)), ended + 1));
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=1"), 1, "{:?}", host.logged.lock().unwrap());
    (home, host, plugin)
}

fn released_once_read(tag: &str, sid: u64, status: &str, other: bool) {
    let (home, host, mut plugin) = no_row(tag, sid, now() - 130, status, other);
    assert_eq!(past_it(&mut plugin, &host, sid), (0, 0), "two minutes past it, never read");
    let read_as = if other { format!("{tag}-new") } else { tag.to_string() };
    feed(&home, &read_as, "allowed", now());
    assert_eq!(past_it(&mut plugin, &host, sid), (1, 0), "read: over, and nothing to leave for");
}

fn released_after_a_newer_login_failure(tag: &str, sid: u64, status: &str, other: bool) {
    let ended = now() - 130;
    let (_home, host, mut plugin) = no_row(tag, sid, ended, status, other);
    assert_eq!(past_it(&mut plugin, &host, sid), (0, 0));
    meets(&mut plugin, sid, met(ended + 60, true, ""));
    assert_eq!(past_it(&mut plugin, &host, sid), (1, 1), "it could not log in after it either");
}

fn released_at_ten_minutes(tag: &str, sid: u64, status: &str, other: bool) {
    let (_home, host, mut plugin) = no_row(tag, sid, now() - 130, status, other);
    assert_eq!(past_it(&mut plugin, &host, sid), (0, 0));
    plugin.rules.logins.age(sid, 470);
    assert_eq!(past_it(&mut plugin, &host, sid), (1, 1));
}

#[test]
fn a_login_to_an_account_never_read_holds_the_pane() {
    let (tag, status) = ("login-never", "unknown");
    released_once_read(tag, 4_385, status, false);
    released_after_a_newer_login_failure(tag, 4_386, status, false);
    released_at_ten_minutes(tag, 4_387, status, false);
}

#[test]
fn a_login_as_an_account_the_feed_never_saw_holds_the_pane() {
    let (tag, status) = ("login-other", "auth_error");
    released_once_read(tag, 4_390, status, true);
    released_after_a_newer_login_failure(tag, 4_401, status, true);
    released_at_ten_minutes(tag, 4_402, status, true);
}

#[test]
fn a_quota_refusal_after_the_login_ends_its_hold_at_once() {
    let (tag, sid) = ("login-quota", 4_395);
    let ended = now() - 130;
    let (_home, host, mut plugin) = logged_in(tag, sid, ended);
    plugin.refused.note(1, &met(ended - 5, false, ""));
    plugin.refused.note(1, &met(ended + 5, false, "fable"));
    assert_eq!(past_it(&mut plugin, &host, sid), (0, 0), "from before the login, and of a model it does not run");
    meets(&mut plugin, sid, met(ended + 60, false, ""));
    assert_eq!(past_it(&mut plugin, &host, sid), (1, 1));
}

/// A pane that needs Fable is out when the account refuses Fable,
/// whatever model it runs at the moment.
#[test]
fn a_fable_refusal_after_the_login_ends_the_hold_of_a_pane_that_needs_it() {
    let (tag, sid) = ("login-quota-fable", 4_389);
    let ended = now() - 130;
    let (_home, host, mut plugin) = logged_in(tag, sid, ended);
    plugin.fable_need.note(sid, &super::super::fable_need::Ask { at: ended - 600, agent: None }, ended - 600);
    assert_eq!(past_it(&mut plugin, &host, sid).0, 0, "nothing refused yet");
    plugin.refused.note(1, &met(ended + 5, false, "fable"));
    assert_eq!(past_it(&mut plugin, &host, sid).0, 1);
}

/// Within the two minutes as well, while the record still shows the login.
#[test]
fn a_quota_refusal_seconds_after_the_login_ends_its_hold() {
    let (tag, sid) = ("login-quota-2m", 4_396);
    let ended = now() - 30;
    let (_home, host, mut plugin) = logged_in(tag, sid, ended);
    meets(&mut plugin, sid, met(ended + 10, false, "opus-5-5"));
    let mut scan = scan_reading(sid, &record(ended - 30, Some(ended)), now());
    assert_eq!(scan.logins.len(), 1);
    sweep_after_notice(&mut plugin, &host, &mut scan);
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=0"), 1, "{:?}", host.logged.lock().unwrap());
    assert_eq!(lines(&host, sid, "quota.moving.told", ""), 1);
}

/// The person logs in once more after that refusal, which only the
/// screen shows while the record still has the login before it.
#[test]
fn a_login_begun_after_a_quota_refusal_holds_the_pane_again() {
    let (tag, sid) = ("login-quota-2nd", 4_398);
    let ended = now() - 30;
    let (_home, host, mut plugin) = logged_in(tag, sid, ended);
    meets(&mut plugin, sid, met(ended + 10, false, "opus-5-5"));
    plugin.rules.logins.screen = |_| Some("Select login method:".into());
    for _ in 0..2 {
        sweep_after_notice(&mut plugin, &host, &mut scan_reading(sid, &record(ended - 30, Some(ended)), now()));
    }
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=1 why=logging_in by=screen"), 1, "{:?}", host.logged.lock().unwrap());
    assert_eq!(lines(&host, sid, "quota.moving.told", ""), 0);
}

/// Another pane there is refused while this one's success screen still
/// waits for a key: the login is said once, and ends with the screen.
#[test]
fn a_quota_refusal_ends_a_screen_login_once_its_screen_is_gone() {
    let (tag, sid) = ("login-quota-scr", 4_397);
    let (home, host, mut plugin) = setup(tag, sid);
    feed(&home, tag, "auth_error", now() - 1_200);
    plugin.rules.logins.screen = |_| Some("Login successful. Press Enter to continue…".into());
    sweep_after_notice(&mut plugin, &host, &mut scan_of(sid, CcActivity::AwaitingUser));
    plugin.rules.logins.age(sid, 30);
    plugin.refused.note(1, &met(now() - 10, false, ""));
    assert_eq!(past_it(&mut plugin, &host, sid), (0, 0), "{:?}", host.logged.lock().unwrap());
    plugin.rules.logins.screen = |_| None;
    assert_eq!(past_it(&mut plugin, &host, sid), (1, 1), "{:?}", host.logged.lock().unwrap());
}
