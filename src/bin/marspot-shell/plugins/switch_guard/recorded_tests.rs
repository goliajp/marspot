//! codex's and gemini's login screens as recorded from the real CLIs,
//! shown in a pane the table would move: the idle screen lets it go,
//! each login screen holds it (P4a) for as long as it shows, however
//! long, and a login left without success (cancelled, or the agent gone
//! from the pane) is over at once.

use std::cell::Cell;

use marspot_adapters::login::{AFTER_LOGIN_S, LONGEST_LOGIN_S};
use marspot_agent::switch::rules::{Col, Row};

use super::login::Change;
use super::tests::Host;
use super::Guard;

const CODEX_TUI: &str = include_str!("../../../../../crates/marspot-adapters/src/fixtures/login/codex-tui.txt");
const GEMINI: &str = include_str!("../../../../../crates/marspot-adapters/src/fixtures/login/gemini-auth.txt");

fn frames(text: &'static str) -> Vec<&'static str> {
    text.split("=== ").skip(1).map(|f| f.split_once('\n').map_or("", |(_, body)| body)).collect()
}

/// The time the guard reads: fixed, so a slow machine cannot move it
/// under a test.
const NOW_AT: i64 = 1_800_000_000;

thread_local! {
    /// The frame the test pane shows.
    static SHOWN: Cell<&'static str> = const { Cell::new("") };
}

fn guard(agent: &'static str) -> Guard {
    let mut g = Guard::new(agent);
    g.screen = |_| Some(SHOWN.with(Cell::get).to_string());
    g.clock = || NOW_AT;
    g
}

/// Pane `sid` shows `frame` as `row` would move it: whether the table
/// lets it go.
fn moves(g: &mut Guard, host: &Host, sid: u64, row: Row, frame: &'static str) -> bool {
    SHOWN.with(|s| s.set(frame));
    g.login(host, sid, Some(2), None);
    let mut p = g.person(sid, false, None);
    g.judge(host, sid, row, Some(2), &mut p).is_some()
}

/// What `frames` show in turn, each a pass that would move the pane.
fn walk(g: &mut Guard, host: &Host, sid: u64, row: Row, frames: &[&'static str]) -> Vec<bool> {
    frames.iter().map(|f| moves(g, host, sid, row, f)).collect()
}

#[test]
fn codexs_idle_screen_lets_the_pane_go_and_its_sign_in_chooser_holds_it_while_it_shows() {
    let host = Host::default();
    let frames = frames(CODEX_TUI);
    let mut g = guard("codex");
    assert!(moves(&mut g, &host, 21, Row::B1, frames[2]), "the TUI's idle prompt");
    assert!(host.said("svc.switch.person").is_empty());

    let mut g = guard("codex");
    let host = Host::default();
    assert!(walk(&mut g, &host, 22, Row::B1, &frames[3..26]).iter().all(|m| !m));
    assert_eq!(host.said("svc.switch.person").len(), 1, "one login: {:?}", host.said("svc.switch.person"));
    g.logins.age(22, 4 * LONGEST_LOGIN_S);
    assert!(!moves(&mut g, &host, 22, Row::B1, frames[25]), "still showing long past any limit");

    assert!(moves(&mut g, &host, 22, Row::B1, frames[26]), "back at the shell: cancelled, over at once");
    assert!(host.said("svc.switch.person").iter().any(|l| l.contains("col=P4a on=0")));

    let host = Host::default();
    let mut g = guard("codex");
    assert!(!moves(&mut g, &host, 23, Row::B1, frames[10]));
    g.settle_logins(&host, &[]);
    assert_eq!(g.person(23, false, None).logging_in, None, "codex gone from the pane, its screen still up");
    assert!(host.said("svc.switch.person").iter().any(|l| l.contains("sid=23 col=P4a on=0")));
}

/// gemini's live wait and its chooser hold the pane; quitting leaves
/// the wait's history line on screen, which does not.
#[test]
fn geminis_wait_and_chooser_hold_the_pane_and_its_history_line_does_not() {
    let host = Host::default();
    let frames = frames(GEMINI);
    let mut g = guard("gemini");
    assert_eq!(walk(&mut g, &host, 31, Row::C1, &frames[..4]), [true; 4], "the shell and the trust dialog");
    assert!(walk(&mut g, &host, 31, Row::C1, &frames[4..21]).iter().all(|m| !m));
    assert_eq!(g.person(31, false, None).col(), Col::P4a);
    assert!(moves(&mut g, &host, 31, Row::C1, frames[21]), "quit: only the history line is left, over at once");

    let mut g = guard("gemini");
    assert!(moves(&mut g, &host, 32, Row::C1, frames[22]), "the shell after it, history and all");
}

/// A pass over pane `sid` showing `frame`, its credential `file` read
/// the way the codex and gemini plugins read it: whether the table lets
/// the pane go.
fn pass(g: &mut Guard, host: &Host, sid: u64, frame: &'static str, file: &std::path::Path) -> bool {
    SHOWN.with(|s| s.set(frame));
    let files = [file.to_path_buf()];
    let seen = super::login::seen_now(g.agent, None, &mut g.creds, &files, (g.clock)());
    g.creds_written(sid, &files);
    g.login(host, sid, Some(2), seen);
    let mut p = g.person(sid, false, None);
    g.judge(host, sid, Row::B1, Some(2), &mut p).is_some()
}

fn write(path: &std::path::Path, text: &str, at: i64) {
    std::fs::write(path, text).unwrap();
    let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(at as u64);
    std::fs::File::options().write(true).open(path).unwrap().set_modified(t).unwrap();
}

/// codex and gemini show no success text: a re-login with the same
/// account rewrites the credential file, and that completes the screen
/// login, which then holds the pane two minutes; without a write,
/// leaving the login screen is a cancel, over at once.
#[test]
fn a_credential_write_during_a_screen_login_holds_the_pane_two_minutes() {
    let codex = ("codex", CODEX_TUI, "auth.json", r#"{"tokens":{"account_id":"acc-1","refresh_token":"x1"}}"#, r#"{"tokens":{"account_id":"acc-1","refresh_token":"x2"}}"#, 2);
    let gemini = ("gemini", GEMINI, "oauth_creds.json", r#"{"access_token":"a1","refresh_token":"r-one"}"#, r#"{"access_token":"a2","refresh_token":"r-one"}"#, 21);
    let dir = marspot_term::test_env::TempDir::new("guard-creds-written");
    for (agent, rec, name, before, after, idle_at) in [codex, gemini] {
        let frames = frames(rec);
        let (login, idle) = (frames[10], frames[idle_at]);
        let file = dir.join(name);
        let now = NOW_AT;
        write(&file, before, now - 600);

        let (host, mut g) = (Host::default(), guard(agent));
        assert!(!pass(&mut g, &host, 41, login, &file), "{agent}: the login screen holds");
        assert!(pass(&mut g, &host, 41, idle, &file), "{agent}: left without a write: a cancel");

        let (host, mut g) = (Host::default(), guard(agent));
        assert!(!pass(&mut g, &host, 42, login, &file));
        write(&file, after, now + 1);
        assert!(!pass(&mut g, &host, 42, idle, &file), "{agent}: the same account logged in again");
        assert_eq!(g.person(42, false, None).col(), Col::P4a);
        // the file keeps its write time, so the clock moves on instead of the login
        assert_eq!(g.logins.screen(42, None, now + AFTER_LOGIN_S), None, "{agent}: under two minutes past the write");
        assert!(matches!(g.logins.screen(42, None, now + 1 + AFTER_LOGIN_S), Some(Change::Off(_))), "{agent}: two minutes past the write");
    }
}
