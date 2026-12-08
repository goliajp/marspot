//! How long a login holds its pane at most: a login screen nobody is at,
//! and a hold carried across a restart of the shell.

use super::*;

/// A login screen nobody finishes stops holding the pane after the
/// longest a login takes, and the same screen starts no login again.
#[test]
fn an_unattended_login_screen_stops_holding_the_pane() {
    let sid = 4_410;
    let (_home, host, mut plugin) = setup("login-unattended", sid);
    plugin.rules.logins.screen = |_| Some("Select login method:".into());
    for _ in 0..2 {
        sweep_after_notice(&mut plugin, &host, &mut scan_of(sid, CcActivity::AwaitingUser));
    }
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=1 why=logging_in by=screen"), 1, "{:?}", host.logged.lock().unwrap());
    assert_eq!(lines(&host, sid, "quota.moving.told", ""), 0);

    plugin.rules.logins.age(sid, marspot_adapters::login::LONGEST_LOGIN_S);
    for _ in 0..2 {
        sweep_after_notice(&mut plugin, &host, &mut scan_of(sid, CcActivity::AwaitingUser));
    }
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=0"), 1, "{:?}", host.logged.lock().unwrap());
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=1"), 1, "the screen left there is no new login");
    assert_eq!(lines(&host, sid, "quota.moving.told", ""), 1, "judged as any pane");
}

/// The shell restarts in the ten minutes after a login, before the
/// account is read, when the record no longer shows the login: the hold
/// is read back and goes on until the account is read.
#[test]
fn a_hold_past_a_login_outlasts_a_restart_of_the_shell() {
    let (tag, sid) = ("login-restart", 4_411);
    let (home, host, mut plugin) = logged_in(tag, sid, now() - 130);
    assert_eq!(past_it(&mut plugin, &host, sid), (0, 0));

    let mut again = stranded_plugin(pane_on_p1(&home, &format!("u-{sid}")), sid);
    again.rules.logins.screen = |_| None;
    again.load_logins(&host);
    assert_eq!(past_it(&mut again, &host, sid), (0, 0), "still held: {:?}", host.logged.lock().unwrap());
    assert!(again.logging_in_now(&host, sid, 1).is_some());
    feed(&home, tag, "allowed", now());
    assert_eq!(past_it(&mut again, &host, sid), (1, 0), "read with the new login: over");
}
