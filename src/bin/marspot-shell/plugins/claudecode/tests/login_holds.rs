//! A pane in a login flow is not moved (the switch rules' P4a column),
//! replayed on the shape of pane 437: a claude started by hand on an
//! account whose week is spent, `/login` queued a moment after the
//! start, the login done half a minute later.  A lost login does not
//! end a pick or a start by hand either.

use std::sync::atomic::{AtomicBool, Ordering};

use super::*;
use crate::plugins::usage::iso_utc;

#[path = "login_holds_unread.rs"]
mod unread;

#[path = "login_holds_kept.rs"]
mod kept;

fn now() -> i64 {
    SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

fn lines(host: &FakeHost, sid: u64, event: &str, what: &str) -> usize {
    let tag = format!("sid={sid} ");
    host.logged.lock().unwrap().iter().filter(|(e, l)| e == event && l.contains(&tag) && l.contains(what)).count()
}

/// P1 is out, P2 has room; the pane is on P1.
fn setup(tag: &str, sid: u64) -> (TestHome, FakeHost, ClaudecodePlugin) {
    let home = quota_home(tag);
    marspot::settings::set_for_test(marspot::settings::Settings { cc_rebalance: marspot::settings::Rebalance::Off, ..Default::default() });
    let host = FakeHost::new(home.join("state"));
    // the hook's record of the model, which a pane needs to be judged at all
    fs::write(model_push_dir().join(format!("u-{sid}")), "opus-5-5\n/t/x.jsonl\nmedium\npids=1\nid=claude-opus-5-5\n").unwrap();
    let mut plugin = stranded_plugin(pane_on_p1(&home, &format!("u-{sid}")), sid);
    plugin.rules.logins.screen = |_| None;
    (home, host, plugin)
}

/// The session record as the CLI writes a `/login` queued at `queued`
/// and, when `ended`, done then.
fn record(queued: i64, ended: Option<i64>) -> String {
    let mut out = format!("{{\"type\":\"queue-operation\",\"operation\":\"enqueue\",\"timestamp\":\"{}\",\"sessionId\":\"s\",\"content\":\"/login\"}}\n", iso_utc(queued));
    if let Some(e) = ended {
        let at = iso_utc(e);
        out.push_str(&format!("{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"<command-name>/login</command-name>\\n<command-args></command-args>\"}},\"timestamp\":\"{at}\"}}\n"));
        out.push_str(&format!("{{\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"<local-command-stdout>Login successful</local-command-stdout>\"}},\"timestamp\":\"{at}\"}}\n"));
    }
    out
}

/// What the scan reads of pane `sid` with `tail` as its record at `at`.
fn scan_reading(sid: u64, tail: &str, at: i64) -> ScanResult {
    let mut scan = scan_of(sid, CcActivity::AwaitingUser);
    scan.logins.extend(super::super::login_flow::read(Some(tail), None, at).map(|l| (sid, l)));
    scan
}

#[test]
fn a_claude_started_by_hand_that_logs_in_is_never_told_to_move() {
    let sid = 4_373;
    let (_home, host, mut plugin) = setup("login-437", sid);
    let start = now() - 40;
    let id = plugin.last_meta[&sid].claude;
    plugin.started_by_hand(&host, sid, id, start, 1, "shell");

    // the login under way: the person is in the browser
    let queued = start + 1;
    for _ in 0..2 {
        sweep_after_notice(&mut plugin, &host, &mut scan_reading(sid, &record(queued, None), now()));
    }
    assert_eq!(lines(&host, sid, "svc.switch.rule", &format!("row=A1 col=P4a verdict=hold why=logging_in since={queued}")), 1, "{:?}", host.logged.lock().unwrap());
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=1 why=logging_in by=records"), 1);

    // done, and for two minutes after
    let done = record(queued, Some(now() - 2));
    sweep_after_notice(&mut plugin, &host, &mut scan_reading(sid, &done, now()));
    assert_eq!(lines(&host, sid, "svc.switch.rule", "col=P4a"), 1, "the same judgement, not said again");

    // two minutes on: the start by hand holds it
    sweep_after_notice(&mut plugin, &host, &mut scan_reading(sid, &done, now() + 130));
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=0"), 1);
    assert_eq!(lines(&host, sid, "svc.switch.rule", "row=A1 col=P1 verdict=hold why=started_by_hand"), 1, "{:?}", host.logged.lock().unwrap());

    assert_eq!(lines(&host, sid, "quota.moving.told", ""), 0, "{:?}", host.logged.lock().unwrap());
    assert!(host.submitted.lock().unwrap().is_empty(), "never moved");
    let facts = plugin.alloc_moved.log().read_since(now() - 60, now() + 60);
    let logins: Vec<_> = facts.iter().filter(|e| e.sid == sid && e.kind == "login_flow").collect();
    assert_eq!(logins.len(), 2, "its start and its end: {facts:?}");
    assert!(logins[0].detail.contains(&format!("occurred_at={queued} on=1 by=records")), "{logins:?}");

    // a refusal of its model after the start ends the hold: judged as any pane
    let refused = quota::Refusal { at: now(), model: "opus-5-5".into(), logged_out: false, window: quota::Window::Week };
    plugin.last_meta.get_mut(&sid).unwrap().refused_at = Some(refused);
    sweep_after_notice(&mut plugin, &host, &mut scan_of(sid, CcActivity::AwaitingUser));
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "moved for the refusal");
}

/// Whether the test screen shows a login.
static SHOWS_LOGIN: AtomicBool = AtomicBool::new(false);

fn test_screen(_sid: u64) -> Option<String> {
    let login = " Paste code here if prompted >";
    Some(if SHOWS_LOGIN.load(Ordering::Relaxed) { login } else { "╭──╮\n│ > │\n╰──╯" }.to_string())
}

/// A pane marspot started claude in, whose person types `/login` at an
/// idle prompt: nothing in the record until it ends, only the screen.
#[test]
fn a_pane_whose_screen_shows_a_login_is_not_moved_until_it_is_gone() {
    let sid = 4_374;
    let (_home, host, mut plugin) = setup("login-screen", sid);
    plugin.rules.logins.screen = test_screen;
    SHOWS_LOGIN.store(true, Ordering::Relaxed);
    for _ in 0..2 {
        sweep_after_notice(&mut plugin, &host, &mut scan_of(sid, CcActivity::AwaitingUser));
    }
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=1 why=logging_in by=screen"), 1, "{:?}", host.logged.lock().unwrap());
    assert_eq!(lines(&host, sid, "svc.switch.rule", "row=A1 col=P4a verdict=hold why=logging_in"), 1);
    assert_eq!(lines(&host, sid, "quota.moving.told", ""), 0);

    // an automatic move about to start on its own way gets no leave to
    assert!(plugin.permit_now(&host, sid, marspot_agent::switch::rules::Row::A6, 1).is_none());
    assert_eq!(lines(&host, sid, "svc.switch.rule", "row=A6 col=P4a verdict=hold why=logging_in"), 1);
    assert!(host.submitted.lock().unwrap().is_empty());

    SHOWS_LOGIN.store(false, Ordering::Relaxed);
    sweep_after_notice(&mut plugin, &host, &mut scan_of(sid, CcActivity::AwaitingUser));
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=0"), 1);
    assert_eq!(lines(&host, sid, "quota.moving.told", ""), 1, "judged as any pane once the login is gone");
}

/// A lost login is no reason to end what the person did: the pane is
/// where they may log in again.
#[test]
fn a_lost_login_does_not_end_a_pick_or_a_start_by_hand() {
    let logged_out = || Some(quota::Refusal { at: now(), model: String::new(), logged_out: true, window: quota::Window::Week });
    for (sid, hand) in [(4_375, false), (4_376, true)] {
        let (_home, host, mut plugin) = setup(&format!("login-lost-{sid}"), sid);
        let at = now() - 30;
        if hand {
            let id = plugin.last_meta[&sid].claude;
            plugin.started_by_hand(&host, sid, id, at, 1, "shell");
        } else {
            plugin.picked_by_hand(&host, sid, at, Some(1));
        }
        plugin.last_meta.get_mut(&sid).unwrap().refused_at = logged_out();
        sweep_after_notice(&mut plugin, &host, &mut scan_of(sid, CcActivity::AwaitingUser));
        let col = if hand { "col=P1" } else { "col=P2" };
        assert_eq!(lines(&host, sid, "quota.pick_lifted", ""), 0, "{:?}", host.logged.lock().unwrap());
        assert_eq!(lines(&host, sid, "svc.switch.rule", &format!("row=A2 {col} verdict=hold")), 1, "{:?}", host.logged.lock().unwrap());
        assert!(host.submitted.lock().unwrap().is_empty());
        assert!(plugin.picks.held(sid).is_some());
    }
}

/// The turn that lost the login ended with a `turn_duration` too: the
/// start by hand holds the pane until a turn of the person's goes well.
#[test]
fn a_turn_that_failed_on_a_lost_login_does_not_end_a_start_by_hand() {
    let sid = 4_379;
    let (_home, host, mut plugin) = setup("login-failed-turn", sid);
    let start = now() - 40;
    let id = plugin.last_meta[&sid].claude;
    plugin.started_by_hand(&host, sid, id, start, 1, "shell");
    let prompt = |at| format!(r#"{{"isSidechain":false,"type":"user","message":{{"role":"user","content":"go on"}},"timestamp":"{}","origin":{{"kind":"human"}}}}"#, iso_utc(at));
    let end = |at| format!(r#"{{"isSidechain":false,"type":"system","subtype":"turn_duration","durationMs":900,"timestamp":"{}"}}"#, iso_utc(at));
    let error = format!(r#"{{"isSidechain":false,"type":"assistant","timestamp":"{}","message":{{"model":"<synthetic>","role":"assistant","content":[{{"type":"text","text":"Login expired · Please run /login"}}]}},"error":"authentication_failed","isApiErrorMessage":true}}"#, iso_utc(start + 11));
    let failed = [prompt(start + 10), error, end(start + 11)].join("\n");
    let scan = |tail: &str| {
        let mut scan = scan_of(sid, CcActivity::AwaitingUser);
        scan.turns_done.extend(marspot_adapters::claude::person_turn::PersonTurns::default().read(tail, start).map(|t| (sid, t)));
        scan
    };
    plugin.last_meta.get_mut(&sid).unwrap().refused_at = super::super::refusal::last_quota_refusal(&failed);
    assert!(plugin.last_meta[&sid].refused_at.as_ref().is_some_and(|r| r.logged_out));
    sweep_after_notice(&mut plugin, &host, &mut scan(&failed));
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P1 on=0"), 0, "{:?}", host.logged.lock().unwrap());
    assert_eq!(lines(&host, sid, "svc.switch.rule", "row=A2 col=P1 verdict=hold"), 1, "{:?}", host.logged.lock().unwrap());
    assert!(host.submitted.lock().unwrap().is_empty(), "not moved");

    let good = [failed, prompt(start + 20), end(start + 29)].join("\n");
    sweep_after_notice(&mut plugin, &host, &mut scan(&good));
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P1 on=0 why=turn_done"), 1, "{:?}", host.logged.lock().unwrap());
}

/// A turn finished during the login ends the start by hand's hold, but
/// the login itself still holds the pane until it is two minutes past.
#[test]
fn a_login_holds_the_pane_though_a_turn_ended_the_start_by_hands_hold() {
    let sid = 4_377;
    let (_home, host, mut plugin) = setup("login-turn", sid);
    let start = now() - 40;
    let id = plugin.last_meta[&sid].claude;
    plugin.started_by_hand(&host, sid, id, start, 1, "shell");
    let mut during = scan_reading(sid, &record(start + 1, None), now());
    during.turns_done.insert(sid, now() - 1);
    sweep_after_notice(&mut plugin, &host, &mut during);
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P1 on=0 why=turn_done"), 1, "{:?}", host.logged.lock().unwrap());
    assert_eq!(lines(&host, sid, "svc.switch.rule", "row=A1 col=P4a verdict=hold"), 1);
    assert_eq!(lines(&host, sid, "quota.moving.told", ""), 0);

    sweep_after_notice(&mut plugin, &host, &mut scan_of(sid, CcActivity::AwaitingUser));
    assert_eq!(lines(&host, sid, "quota.moving.told", ""), 1, "scheduled once the login is over");
}

/// A login said for a pane the rules then stop judging (its claude no
/// longer bound) still ends once nothing shows it, and no longer holds
/// a move of the pane.
#[test]
fn a_login_ends_though_its_pane_is_no_longer_judged() {
    let sid = 4_378;
    let (_home, host, mut plugin) = setup("login-unjudged", sid);
    sweep_after_notice(&mut plugin, &host, &mut scan_reading(sid, &record(now() - 5, None), now()));
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=1"), 1, "{:?}", host.logged.lock().unwrap());

    let mut unbound = scan_of(sid, CcActivity::AwaitingUser);
    unbound.new_meta.remove(&sid);
    sweep_after_notice(&mut plugin, &host, &mut unbound);
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=0"), 1, "{:?}", host.logged.lock().unwrap());
    assert!(plugin.logging_in_now(&host, sid, 1).is_none(), "no longer logging in");
}

/// The feed has P1 as `status`, read at `read`, with most of its week
/// left; P2 has room.
fn feed(home: &TestHome, tag: &str, status: &str, read: i64) {
    let p1 = leaving::account(&format!("{tag}1@example"), 0.3, leaving::RENEWS, read);
    let p2 = leaving::account(&format!("{tag}2@example"), 0.2, leaving::RENEWS, now());
    leaving::write_feed(home, &[p1.replace("allowed", status), p2]);
}

/// P1 is closed for the login it lacked, last read twenty minutes ago; the
/// person in the pane on it logged in, done at `ended`, and the scan saw
/// that login.
fn logged_in(tag: &str, sid: u64, ended: i64) -> (TestHome, FakeHost, ClaudecodePlugin) {
    let (home, host, mut plugin) = setup(tag, sid);
    feed(&home, tag, "auth_error", now() - 1_200);
    let mut during = scan_reading(sid, &record(ended - 30, Some(ended)), ended + 1);
    sweep_after_notice(&mut plugin, &host, &mut during);
    assert_eq!(lines(&host, sid, "svc.switch.person", "col=P4a on=1"), 1, "{:?}", host.logged.lock().unwrap());
    (home, host, plugin)
}

/// Two sweeps of a scan that shows no login any more.
fn past_it(plugin: &mut ClaudecodePlugin, host: &FakeHost, sid: u64) -> (usize, usize) {
    sweep_after_notice(plugin, host, &mut scan_of(sid, CcActivity::AwaitingUser));
    (lines(host, sid, "svc.switch.person", "col=P4a on=0"), lines(host, sid, "quota.moving.told", ""))
}

#[test]
fn a_pane_just_logged_in_is_held_until_its_account_is_read() {
    let (tag, sid) = ("login-unread", 4_379);
    let ended = now() - 130;
    let (home, host, mut plugin) = logged_in(tag, sid, ended);
    assert_eq!(past_it(&mut plugin, &host, sid), (0, 0), "two minutes past it, not read since");
    assert!(plugin.logging_in_now(&host, sid, 1).is_some(), "nor by a move on its own way");

    feed(&home, tag, "allowed", now());
    assert_eq!(past_it(&mut plugin, &host, sid), (1, 0), "read with the new login: over, and nothing to leave for");
}

/// A logout only the pane met: the feed has the old numbers still.
#[test]
fn a_pane_logged_in_after_a_logout_it_met_itself_is_held_unless_it_meets_another() {
    let (tag, sid) = ("login-met", 4_380);
    let ended = now() - 130;
    let (home, host, mut plugin) = logged_in(tag, sid, ended);
    feed(&home, tag, "allowed", now() - 600);
    let met = |at| Some(quota::Refusal { at, model: String::new(), logged_out: true, window: quota::Window::Week });
    plugin.last_meta.get_mut(&sid).unwrap().refused_at = met(ended - 60);
    assert_eq!(past_it(&mut plugin, &host, sid), (0, 0));
    plugin.last_meta.get_mut(&sid).unwrap().refused_at = met(ended + 60);
    assert_eq!(past_it(&mut plugin, &host, sid), (1, 1), "it could not log in after it either");
}

#[test]
fn a_login_that_did_not_open_its_account_stops_holding_the_pane() {
    let (tag, sid) = ("login-read", 4_381);
    let ended = now() - 130;
    let (home, host, mut plugin) = logged_in(tag, sid, ended);
    feed(&home, tag, "auth_error", ended + 10);
    assert_eq!(past_it(&mut plugin, &host, sid), (1, 1), "read since, and closed again");
}

#[test]
fn an_account_never_read_after_a_login_holds_the_pane_ten_minutes_and_no_longer() {
    let sid = 4_382;
    let (_home, host, mut plugin) = logged_in("login-limit", sid, now() - super::super::login_flow::UNREAD_S);
    assert_eq!(past_it(&mut plugin, &host, sid), (1, 1));
}

#[test]
fn a_login_to_an_account_out_of_quota_holds_the_pane_two_minutes_as_before() {
    let (tag, sid) = ("login-spent", 4_383);
    let (home, host, mut plugin) = logged_in(tag, sid, now() - 130);
    feed(&home, tag, "rejected", now() - 600);
    assert_eq!(past_it(&mut plugin, &host, sid), (1, 1));
}

/// `claude auth login` in the pane: it ended when it is first gone.
#[test]
fn a_login_process_holds_the_pane_until_its_account_is_read() {
    let (tag, sid) = ("login-proc", 4_384);
    let (home, host, mut plugin) = setup(tag, sid);
    feed(&home, tag, "auth_error", now() - 1_200);
    let mut during = scan_of(sid, CcActivity::AwaitingUser);
    during.logins.insert(sid, (now() - 900, "process", None));
    sweep_after_notice(&mut plugin, &host, &mut during);
    assert_eq!(past_it(&mut plugin, &host, sid), (0, 0));
    feed(&home, tag, "allowed", now());
    assert_eq!(past_it(&mut plugin, &host, sid), (1, 0));
}
