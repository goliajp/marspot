//! The guard over the codex, gemini and kimi rows of the table: each
//! person state made the way the plugins make it, each row judged in
//! it, and what holds a pane ending when it should.

use std::path::PathBuf;
use std::sync::Mutex;

use marspot_agent::switch::rules::{self, Cell, Col, PersonState, Row};
use marspot_proc::ProcId;

use super::holds::{By, End, Holds};
use super::login::{Change, Logins};
use super::Guard;
use crate::plugins::claudecode::rooms::unix_now;
use crate::plugins::{pty_op, LogLevel, PluginError, PluginHost};

pub(crate) const ROWS: [(Row, &str); 6] = [(Row::B1, "codex"), (Row::B2, "codex"), (Row::B3, "codex"), (Row::C1, "gemini"), (Row::D1, "kimi"), (Row::D2, "kimi")];

#[derive(Default)]
pub(crate) struct Host {
    pub(crate) logs: Mutex<Vec<(String, String)>>,
}

impl PluginHost for Host {
    fn state_dir(&self) -> Result<PathBuf, PluginError> {
        Err(PluginError::Other("no state in these tests".into()))
    }
    fn log(&self, _l: LogLevel, t: &str, m: &str) {
        self.logs.lock().unwrap().push((t.to_string(), m.to_string()));
    }
    fn submit_pty_op_at(&self, _sid: u64, _op: pty_op::PtyOp, _start_at: usize) -> Result<(), PluginError> {
        Ok(())
    }
}

impl Host {
    pub(crate) fn said(&self, tag: &str) -> Vec<String> {
        self.logs.lock().unwrap().iter().filter(|(t, _)| t == tag).map(|(_, m)| m.clone()).collect()
    }
}

const ID: ProcId = ProcId { pid: 4242, start_us: 1_700_000_000_000_000 };

/// A guard for `agent` with pane `sid` put in column `col` the way the
/// plugin puts it there; the person state it judges by.
fn in_col(host: &Host, agent: &'static str, sid: u64, col: Col) -> (Guard, PersonState) {
    let mut g = Guard::new(agent);
    g.screen = |_| None;
    match col {
        Col::P1 => g.saw(host, sid, ID, Some(2), Some("shell".into()), None),
        Col::P2 => g.picked(host, sid, 2),
        Col::P4a => g.login(host, sid, Some(2), Some((unix_now(), "process"))),
        Col::P5 => pty_op::locks::publish([sid].into_iter()),
        _ => {}
    }
    let p = g.person(sid, col == Col::P3, (col == Col::P4b).then(unix_now));
    (g, p)
}

#[test]
fn every_codex_gemini_and_kimi_row_is_judged_by_the_table_in_every_column() {
    let _locks = pty_op::locks::exclusive();
    for (row, agent) in ROWS {
        for (i, col) in Col::ALL.into_iter().enumerate() {
            let sid = 9_000 + i as u64;
            let host = Host::default();
            let (mut g, mut p) = in_col(&host, agent, sid, col);
            assert_eq!(p.col(), col, "{row:?} {col:?}: the state made is that column");
            let permit = g.judge(&host, sid, row, Some(2), &mut p);
            let want = rules::cell(row, col);
            match want {
                Cell::Countdown => assert!(permit.as_ref().is_some_and(|p| p.countdown() && p.row() == row), "{row:?} {col:?}"),
                Cell::Direct => assert!(permit.as_ref().is_some_and(|p| !p.countdown()), "{row:?} {col:?}"),
                _ => assert!(permit.is_none(), "{row:?} {col:?}"),
            }
            let line = format!("sid={sid} agent={agent} row={} col={} verdict={}", row.id(), col.id(), if permit.is_some() { want.word() } else { "hold" });
            let rule = host.said("svc.switch.rule");
            assert!(rule.len() == 1 && rule[0].starts_with(&line), "{line}: {rule:?}");
            g.judge(&host, sid, row, Some(2), &mut p);
            assert_eq!(host.said("svc.switch.rule").len(), 1, "said once while it stands");
            pty_op::locks::publish(std::iter::empty());
        }
    }
}

#[test]
fn a_login_screen_seen_as_a_move_is_judged_holds_the_pane() {
    let host = Host::default();
    let mut g = Guard::new("codex");
    g.screen = |_| Some("  Sign in with ChatGPT to use Codex\n".into());
    let mut p = g.person(7, false, None);
    assert!(g.judge(&host, 7, Row::B1, Some(2), &mut p).is_none());
    assert_eq!(p.col(), Col::P4a);
    assert!(host.said("svc.switch.person")[0].contains("col=P4a on=1 why=logging_in by=screen"));
    assert!(g.person(7, false, None).logging_in.is_some(), "and stays in it");
}

#[test]
fn a_start_by_hand_ends_with_its_process_or_its_first_turn_and_a_pick_outlives_the_switch() {
    let other = ProcId { pid: ID.pid + 1, start_us: ID.start_us + 1 };
    let mut h = Holds::default();
    h.note(1, 100, By::Hand(ID), Some(2));
    assert_eq!(h.saw(1, ID, None), None, "no turn ended yet");
    assert_eq!(h.saw(1, ID, Some(100)), None, "a turn that ended before the start");
    assert_eq!(h.saw(1, ID, Some(101)), Some(End::TurnDone));
    h.note(2, 100, By::Hand(ID), Some(2));
    assert_eq!(h.saw(2, other, None), Some(End::Exited));
    h.note(3, 100, By::Pick, Some(1));
    assert_eq!(h.saw(3, other, Some(200)), None);
    assert_eq!(h.saw(3, ID, Some(200)), None, "a pick is not a turn's to end");
    assert!(!h.refused(3, 100) && h.refused(3, 101), "only a refusal after the pick");
    assert!(!h.week(3, 2, 5_000), "another account's week");
    assert!(!h.week(3, 1, 5_000), "the first reading");
    assert!(!h.week(3, 1, 5_100), "the same week read again");
    assert!(h.week(3, 1, 5_000 + 7 * 86_400), "the next week");
}

#[test]
fn the_holds_read_back_what_they_wrote() {
    let mut h = Holds::default();
    h.note(5, 100, By::Hand(ID), Some(2));
    h.note(6, 200, By::Pick, None);
    h.week(6, 3, 9_000);
    h.note(8, 300, By::Pick, Some(1));
    h.shown_from_any(8);
    assert!(h.refused_from(8, 301, 250) && !h.refused_from(6, 301, 199), "a hand-off counts an agent up before it");
    let text = h.encode();
    let back = Holds::decode(&format!("{text}junk\n7\tx\n"));
    assert_eq!((back.held(5), back.held(6), back.held(7)), (Some((By::Hand(ID), 100)), Some((By::Pick, 200)), None));
    assert_eq!(back.encode(), text);
    let old = Holds::decode("9\t50\t-\t-\tpick\n");
    assert!(old.refused_from(9, 51, 50) && !old.refused_from(9, 51, 49), "a line from before counts from the hold");
}

#[test]
fn a_login_counts_two_minutes_after_it_was_last_seen() {
    let mut l = Logins::default();
    assert!(matches!(l.read(1, Some((90, "process")), 100), Some(Change::On(_))));
    assert_eq!(l.read(1, None, 219), None);
    assert_eq!(l.since(1), Some(90));
    assert!(matches!(l.read(1, None, 220), Some(Change::Off(_))));
    assert_eq!(l.since(1), None);
    // a login file written at 50 counts until 170
    l.read(2, Some((50, "file")), 100);
    assert_eq!(l.read(2, None, 169), None);
    assert!(matches!(l.read(2, None, 170), Some(Change::Off(_))));
}

#[test]
fn a_screen_login_holds_two_minutes_only_past_a_seen_success() {
    use marspot_adapters::login::Screen;
    let mut l = Logins::default();
    l.read(1, Some((100, "screen")), 100);
    assert_eq!(l.screen(1, Some(Screen::Flow), 5_000), None, "no limit while it shows");
    assert_eq!(l.screen(1, Some(Screen::Done), 5_010), None);
    assert_eq!(l.screen(1, None, 5_129), None);
    assert!(matches!(l.screen(1, None, 5_130), Some(Change::Off(_))));
    l.read(2, Some((100, "screen")), 100);
    assert!(matches!(l.screen(2, None, 101), Some(Change::Off(_))), "left without success");
}

#[test]
fn a_login_process_during_a_screen_login_holds_two_minutes_past_its_end() {
    let mut l = Logins::default();
    l.read(1, Some((100, "screen")), 100);
    assert_eq!(l.read(1, Some((150, "process")), 160), None);
    assert_eq!(l.screen(1, None, 279), None, "the process last seen at 160");
    assert!(matches!(l.screen(1, None, 280), Some(Change::Off(_))));

    let host = Host::default();
    let mut g = Guard::new("codex");
    g.screen = |_| None;
    let now = unix_now();
    g.login(&host, 7, Some(2), Some((now, "screen")));
    g.login(&host, 7, Some(2), Some((now, "process")));
    g.login(&host, 7, Some(2), None);
    assert_eq!(g.person(7, false, None).col(), Col::P4a, "the process ended, its screen gone");
    g.logins.age(7, 120);
    g.login(&host, 7, Some(2), None);
    assert_eq!(g.person(7, false, None).logging_in, None, "two minutes on");
}

#[test]
fn a_credential_file_holds_the_pane_only_when_an_account_logged_in() {
    let dir = std::env::temp_dir().join(format!("marspot-guard-creds-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("oauth_creds.json");
    std::fs::write(&file, r#"{"access_token":"a1","refresh_token":"r-one"}"#).unwrap();
    let host = Host::default();
    let mut g = Guard::new("gemini");
    g.screen = |_| None;
    let look = |g: &mut Guard| {
        let seen = super::login::seen_now("gemini", None, &mut g.creds, std::slice::from_ref(&file), unix_now());
        g.login(&host, 4, Some(2), seen);
        g.person(4, false, None).col()
    };
    assert_ne!(look(&mut g), Col::P4a, "a file there before");
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(1);
    std::fs::write(&file, r#"{"access_token":"a2","refresh_token":"r-one"}"#).unwrap();
    std::fs::File::options().write(true).open(&file).unwrap().set_modified(later).unwrap();
    assert_ne!(look(&mut g), Col::P4a, "a token refresh");
    let mut p = g.person(4, false, None);
    assert!(g.judge(&host, 4, Row::C1, Some(2), &mut p).is_some(), "the pane may move");
    std::fs::write(&file, r#"{"access_token":"a3","refresh_token":"r-two"}"#).unwrap();
    std::fs::File::options().write(true).open(&file).unwrap().set_modified(later + std::time::Duration::from_secs(1)).unwrap();
    assert_eq!(look(&mut g), Col::P4a, "another account logged in");
    let mut p = g.person(4, false, None);
    assert!(g.judge(&host, 4, Row::C1, Some(2), &mut p).is_none(), "the pane stays");
    assert!(host.said("svc.switch.person").iter().any(|l| l.contains("col=P4a on=1 why=logging_in by=file")));
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_next_week_of_the_picked_account_lifts_the_pick() {
    let host = Host::default();
    let mut g = Guard::new("codex");
    g.screen = |_| None;
    g.picked(&host, 5, 3);
    assert_eq!(g.person(5, false, None).col(), Col::P2);
    g.week(&host, 5, 3, 10_000);
    g.week(&host, 5, 3, 10_000 + 60);
    assert_eq!(g.person(5, false, None).col(), Col::P2, "the same week read again");
    g.week(&host, 5, 3, 10_000 + 7 * 86_400);
    assert_ne!(g.person(5, false, None).col(), Col::P2, "the week renewed");
    assert!(host.said("svc.switch.person").iter().any(|l| l == "sid=5 col=P2 on=0 why=week_renewed"));
}

/// A pane a person handed to codex, gemini or kimi from another agent's
/// menu (M4) is a pick there: every automatic row of that agent holds it.
#[test]
fn a_hand_off_by_hand_holds_the_pane_as_a_pick_against_every_automatic_row() {
    use crate::plugins::handoff::{handed, Agent};
    for (n, (agent, to)) in [("codex", Agent::Codex), ("gemini", Agent::Gemini), ("kimi", Agent::Kimi)].into_iter().enumerate() {
        let sid = 9_500 + n as u64;
        handed::handed(handed::Handed { sid, to, profile: 3, at: unix_now() });
        let host = Host::default();
        let mut g = Guard::new(agent);
        g.screen = |_| None;
        g.take_handed(&host, to);
        assert!(host.said("svc.switch.handed")[0].starts_with(&format!("sid={sid} agent={agent} account=P3")));
        for (row, _) in ROWS.into_iter().filter(|(_, a)| *a == agent) {
            let mut p = g.person(sid, false, None);
            assert_eq!(p.col(), Col::P2, "{agent} {row:?}");
            assert!(g.judge(&host, sid, row, Some(3), &mut p).is_none(), "{agent} {row:?}");
        }
        g.take_handed(&host, to);
        assert_eq!(host.said("svc.switch.handed").len(), 1, "taken once");
    }
}

/// The turn ends gemini's and kimi's hooks report, as the message
/// process keeps them, end a start by hand: gemini on any turn's end,
/// kimi only on a turn no message started; one that failed ends
/// neither.
#[test]
fn a_hook_reported_turn_end_ends_a_start_by_hand() {
    use marspot_peer::mail::turns::{Report, Turns};
    let dir = std::env::temp_dir().join(format!("marspot-guard-turns-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut turns = Turns::load(&dir);
    let report = |turns: &mut Turns, session: &str, (end, failed): (bool, bool), ids: &[&str], at_s: i64| {
        // each message here started its turn, as marspot's wake line does
        let ids: Vec<String> = ids.iter().map(|i| i.to_string()).collect();
        let r = Report { pane: format!("uds:/{session}.sock"), session: session.into(), end, opened: ids.clone(), ids, transcript: None, text: None, who: None, failed };
        turns.report(r, at_s * 1000);
    };
    let started = unix_now() - 100;
    for (sid, agent, every) in [(61, "gemini", true), (62, "kimi", false)] {
        let host = Host::default();
        let mut g = Guard::new(agent);
        g.screen = |_| None;
        g.turns = super::turn_ends::HookTurns::at(dir.clone());
        let session = format!("s-{agent}");
        let id = ProcId { pid: 5000 + sid as i32, start_us: started as u64 * 1_000_000 };
        g.saw(&host, sid, id, Some(1), Some("shell".into()), None);
        assert_eq!(g.hook_done(sid, Some(&session), every), None, "no turn reported yet");
        report(&mut turns, &session, (true, true), &[], started + 5);
        let done = g.hook_done(sid, Some(&session), every);
        g.saw(&host, sid, id, Some(1), None, done);
        assert_eq!(g.person(sid, false, None).col(), Col::P1, "{agent}: a turn that failed");
        report(&mut turns, &session, (false, false), &["m-1"], started + 10);
        report(&mut turns, &session, (true, false), &[], started + 20);
        let done = g.hook_done(sid, Some(&session), every);
        g.saw(&host, sid, id, Some(1), None, done);
        let lifted = host.said("svc.switch.person").iter().any(|l| l.contains("col=P1 on=0 why=turn_done"));
        assert_eq!(lifted, every, "{agent}: a turn a message started");
        report(&mut turns, &session, (true, false), &[], started + 30);
        let done = g.hook_done(sid, Some(&session), every);
        g.saw(&host, sid, id, Some(1), None, done);
        assert!(host.said("svc.switch.person").iter().any(|l| l.contains("col=P1 on=0 why=turn_done")), "{agent}");
        assert_ne!(g.person(sid, false, None).col(), Col::P1, "{agent}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_person_moving_the_pane_cancels_its_count() {
    crate::plugins::claudecode::countdown::count_in_this_test();
    let host = Host::default();
    let mut g = Guard::new("kimi");
    g.screen = |_| None;
    let mut p = g.person(11, false, None);
    let permit = g.judge(&host, 11, Row::D1, Some(2), &mut p).unwrap();
    assert_eq!(g.count(&host, 11, permit, (2, 3), true), super::Gate::Wait, "the count starts");
    assert_eq!(g.running_row(11), Some(Row::D1));
    g.picked(&host, 11, 3);
    assert_eq!(g.running_row(11), None);
    assert!(host.said("svc.switch.countdown.cancelled")[0].contains("by=picked"));
}
