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
