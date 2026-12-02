//! claude's login screens as recorded from the real CLI, shown in a
//! pane whose account is spent: each login screen holds the pane (P4a),
//! a login cancelled is over as soon as no login shows or claude is
//! gone, and a done one holds two minutes past its success screen.

use std::cell::Cell;

use super::*;

const LOGIN: &str = include_str!("../../../../../../crates/marspot-adapters/src/fixtures/login/claude-login.txt");
const CANCEL: &str = include_str!("../../../../../../crates/marspot-adapters/src/fixtures/login/claude-login-cancel.txt");

fn frames(text: &'static str) -> Vec<&'static str> {
    text.split("=== ").skip(1).map(|f| f.split_once('\n').map_or("", |(_, body)| body)).collect()
}

thread_local! {
    /// The frame the test pane shows.
    static SHOWN: Cell<&'static str> = const { Cell::new("") };
}

fn shown(_sid: u64) -> Option<String> {
    Some(SHOWN.with(Cell::get).to_string())
}

fn show(frame: &'static str) {
    SHOWN.with(|s| s.set(frame));
}

fn lines(host: &FakeHost, sid: u64, event: &str, what: &str) -> usize {
    let tag = format!("sid={sid} ");
    host.logged.lock().unwrap().iter().filter(|(e, l)| e == event && l.contains(&tag) && l.contains(what)).count()
}

/// P1 is out, P2 has room; the pane is on P1 and shows `SHOWN`.
fn setup(tag: &str, sid: u64) -> (TestHome, FakeHost, ClaudecodePlugin) {
    let home = quota_home(tag);
    marspot::settings::set_for_test(marspot::settings::Settings { cc_rebalance: marspot::settings::Rebalance::Off, ..Default::default() });
    let host = FakeHost::new(home.join("state"));
    fs::write(model_push_dir().join(format!("u-{sid}")), "opus-5-5\n/t/x.jsonl\nmedium\npids=1\nid=claude-opus-5-5\n").unwrap();
    let mut plugin = stranded_plugin(pane_on_p1(&home, &format!("u-{sid}")), sid);
    plugin.rules.logins.screen = shown;
    (home, host, plugin)
}

fn sweep_showing(plugin: &mut ClaudecodePlugin, host: &FakeHost, sid: u64, frame: &'static str) {
    show(frame);
    sweep_after_notice(plugin, host, &mut scan_of(sid, CcActivity::AwaitingUser));
}

/// Every screen of a first-run login, method to success, holds the
/// pane as one login; past its success screen the idle prompt holds it
/// until two minutes have gone.
#[test]
fn a_recorded_login_holds_the_pane_until_two_minutes_past_its_success() {
    let sid = 4_391;
    let (_home, host, mut plugin) = setup("login-rec-done", sid);
    let frames = frames(LOGIN);
    for f in &frames[3..] {
        sweep_showing(&mut plugin, &host, sid, f);
    }
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=1 why=logging_in by=screen"), 1, "{:?}", host.logged.lock().unwrap());
    assert_eq!(lines(&host, sid, "svc.switch.rule", "row=A1 col=P4a verdict=hold why=logging_in"), 1);
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=0"), 0);

    sweep_showing(&mut plugin, &host, sid, "╭──╮\n│ > │\n╰──╯");
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=0"), 0, "Enter pressed: still in it");
    assert_eq!(lines(&host, sid, "quota.moving.told", ""), 0);

    plugin.rules.logins.age(sid, marspot_adapters::login::AFTER_LOGIN_S);
    sweep_showing(&mut plugin, &host, sid, "╭──╮\n│ > │\n╰──╯");
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=0"), 1, "{:?}", host.logged.lock().unwrap());
    assert_eq!(lines(&host, sid, "quota.moving.told", ""), 1, "judged as any pane after the two minutes");
}

/// The shell before claude and claude's theme screen are no login: the
/// pane is told it moves.
#[test]
fn the_screens_before_the_login_do_not_hold_the_pane() {
    let sid = 4_392;
    let (_home, host, mut plugin) = setup("login-rec-before", sid);
    sweep_showing(&mut plugin, &host, sid, frames(LOGIN)[2]);
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a"), 0, "{:?}", host.logged.lock().unwrap());
    assert_eq!(lines(&host, sid, "quota.moving.told", ""), 1);
}

/// Esc on the code screen goes back to the method: still a login.  A
/// login no screen shows any more, without its success, is over at once.
#[test]
fn a_cancelled_login_is_over_as_soon_as_no_login_shows() {
    let sid = 4_393;
    let (_home, host, mut plugin) = setup("login-rec-cancel", sid);
    let frames = frames(CANCEL);
    for f in &frames[3..] {
        sweep_showing(&mut plugin, &host, sid, f);
    }
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=1"), 1, "{:?}", host.logged.lock().unwrap());
    assert_eq!(lines(&host, sid, "quota.moving.told", ""), 0);

    sweep_showing(&mut plugin, &host, sid, frames[0]);
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=0"), 1, "{:?}", host.logged.lock().unwrap());
    assert_eq!(lines(&host, sid, "quota.moving.told", ""), 1, "judged as any pane at once");
}

/// claude quit at the method screen: its last screen stays in the
/// shell's scrollback, but with claude gone from the pane the login is
/// over.
#[test]
fn a_login_whose_claude_is_gone_is_over_though_its_screen_stays() {
    let sid = 4_394;
    let (_home, host, mut plugin) = setup("login-rec-gone", sid);
    let frames = frames(CANCEL);
    let last = frames[frames.len() - 1];
    sweep_showing(&mut plugin, &host, sid, last);
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=1"), 1, "{:?}", host.logged.lock().unwrap());

    plugin.last_meta.remove(&sid);
    sweep_showing(&mut plugin, &host, sid, last);
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=0"), 1, "{:?}", host.logged.lock().unwrap());
}
