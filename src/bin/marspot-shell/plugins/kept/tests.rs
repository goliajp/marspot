//! The keeper against a sandbox state directory and the ops host: what
//! it types into an empty kept pane, when it looks again, how a pane it
//! opened again is bound to its row, what it does when an open or a
//! bind fails, and what it remembers across shell processes.

use std::sync::Arc;
use std::time::SystemTime;

use marspot_proc::{ProcId, ProcTable};
use marspot_term::kept_panes;
use marspot_term::test_env::{EnvGuard, TempDir};

use super::*;
use crate::observe::Session;
use crate::plugins::handoff::Agent;
use crate::plugins::l3_support_tests::{NoPane, OpsHost, until};
use crate::plugins::usage::login_read::signed_in::fixture::{log_in, log_out};

/// One shell for the whole test process, started 5 s before it was first asked for.
pub(super) fn young_shell() -> ProcId {
    static AT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let us = *AT.get_or_init(|| (SystemTime::now() - Duration::from_secs(5)).duration_since(SystemTime::UNIX_EPOCH).unwrap().as_micros() as u64);
    ProcId { pid: 4242, start_us: us }
}

pub(super) fn obs(sids: &[u64]) -> Observation {
    let session = |sid: u64| -> Session {
        let mut s = crate::observe::tests::session_with(Vec::new(), 0);
        s.entry.id = sid;
        s.shell = Some(young_shell());
        s
    };
    Observation { at: Instant::now(), table: ProcTable::from_rows(Vec::new()), sessions: sids.iter().map(|s| session(*s)).collect() }
}

pub(super) fn kimi_row(sid: Option<u64>) -> Kept {
    Kept { name: Some("legal".into()), cwd: "/w/roles/legal".into(), agent: "kimi".into(), profile: Some(3), model: Some("kimi-code/k3".into()), sid, extra: Default::default() }
}

pub(super) struct World {
    _env: EnvGuard,
    pub(super) dir: TempDir,
    pub(super) host: OpsHost,
}

pub(super) fn world(tag: &str) -> World {
    let dir = TempDir::new(tag);
    let mut env = EnvGuard::new();
    env.set("MARSPOT_STATE_DIR", dir.join("state")).set("HOME", dir.join("home"));
    log_in(Agent::Kimi, &dir.join("home/.kimi-code-profile-3"), "three");
    let host = OpsHost::new(dir.join("state/plugins/kept"), Arc::new(NoPane));
    World { _env: env, dir, host }
}

pub(super) fn plugin(host: &OpsHost) -> KeptPlugin {
    let mut p = KeptPlugin { pace: Pace::own(), ..KeptPlugin::new() };
    p.init(host).unwrap();
    p
}

/// A tick once the keeper's thread has done what it was asked.
pub(super) fn settled(p: &mut KeptPlugin, host: &OpsHost, o: &Observation) {
    p.io.as_ref().unwrap().settle();
    p.look(host, o);
    // a start's line is made on the keeper's thread and handed over on the next tick
    while p.building.is_some() {
        p.io.as_ref().unwrap().settle();
        p.look(host, o);
    }
}

pub(super) fn session_dir(sid: u64) {
    std::fs::create_dir_all(marspot_term::session_registry::session_dir(sid)).unwrap();
}

pub(super) fn logged(host: &OpsHost, tag: &str) -> usize {
    host.logged.lock().unwrap().iter().filter(|(e, _)| e == tag).count()
}

#[test]
fn an_empty_kept_pane_gets_its_agent_on_its_account_and_model() {
    let w = world("kept-start");
    session_dir(77);
    kept_panes::keep(kimi_row(Some(77))).unwrap();
    let mut p = plugin(&w.host);
    p.opened_here.insert(77);
    settled(&mut p, &w.host, &obs(&[77]));
    let sent = w.host.sent.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "{sent:?}");
    let line = &sent[0].1;
    let home = w.dir.join("home/.kimi-code-profile-3");
    for want in [format!("KIMI_CODE_HOME='{}'", home.display()), "kimi -m kimi-code/k3".into(), "( cd '/w/roles/legal' && ".into()] {
        assert!(line.contains(&want), "{want} missing from {line}");
    }
    let labels = w.host.submitted.lock().unwrap()[0].1.clone();
    assert_eq!(labels.first(), Some(&"stop_if_process"), "an agent already there ends the run: {labels:?}");
    assert_eq!(labels.iter().position(|l| *l == "untouched").map(|i| i + 1), labels.iter().position(|l| *l == "start"), "{labels:?}");
    assert_eq!(crate::plugins::launches::reason_of("kept.keep_open"), "keep_open");
    settled(&mut p, &w.host, &obs(&[77]));
    assert_eq!(w.host.sent.lock().unwrap().len(), 1, "once per pane in one process");
    assert!(p.next.is_none(), "nothing left to do until something changes: {:?}", p.next);
    assert_eq!(p.tick_due(), TickDue::Event);
}

#[test]
fn a_pane_that_was_there_waits_for_its_cold_restore_first() {
    let w = world("kept-wait");
    session_dir(78);
    kept_panes::keep(kimi_row(Some(78))).unwrap();
    let mut p = plugin(&w.host);
    settled(&mut p, &w.host, &obs(&[78]));
    assert!(w.host.sent.lock().unwrap().is_empty(), "the cold restore's window is still open");
    let at = p.next.expect("a tick when the window closes");
    assert!(at > Instant::now() + cold::WINDOW - Duration::from_secs(10), "woken when the window closes, not polled");
}

#[test]
fn a_kept_pane_whose_session_is_not_back_waits_a_while_then_counts_as_gone() {
    let w = world("kept-idle");
    session_dir(80);
    session_dir(81);
    kept_panes::keep(kimi_row(Some(80))).unwrap();
    kept_panes::keep(Kept { name: Some("cfo".into()), ..kimi_row(Some(81)) }).unwrap();
    let mut p = plugin(&w.host);
    p.opened_here.insert(81);
    for _ in 0..cold::CAP {
        p.pace.note_start();
    }
    p.pace.set_last_start(None);
    // 80's session process is not running; 81's start is past the cap
    settled(&mut p, &w.host, &obs(&[81]));
    assert!(w.host.sent.lock().unwrap().is_empty());
    let due = p.next.expect("a bounded wait for 80's session process");
    assert!(due > Instant::now() + LIVE_WAIT - Duration::from_secs(5) && due <= Instant::now() + LIVE_WAIT, "{due:?}");
    assert_eq!(logged(&w.host, "capped"), 1);
    // past the wait it is opened again like a pane that is gone
    p.dead.insert(80, Instant::now() - LIVE_WAIT);
    settled(&mut p, &w.host, &obs(&[81]));
    assert_eq!(logged(&w.host, "not_back"), 1);
    assert!(p.gone.contains_key(&Ident::Sid(80)), "counted as gone: {:?}", p.gone);
    // a start held by the stagger is due when the stagger ends
    let mut p = plugin(&w.host);
    p.opened_here.insert(81);
    p.pace.note_start();
    settled(&mut p, &w.host, &obs(&[80, 81]));
    let due = p.next.expect("due when the stagger ends");
    assert!(due <= Instant::now() + cold::STAGGER && due > Instant::now() + cold::STAGGER - Duration::from_secs(1), "{due:?}");
}

#[test]
fn a_gone_kept_pane_that_cannot_be_opened_is_tried_less_often_then_left_until_a_keep() {
    let w = world("kept-open");
    kept_panes::keep(kimi_row(Some(79))).unwrap();
    let mut p = plugin(&w.host);
    p.opener = Arc::new(|_| Err("no core".into()));
    settled(&mut p, &w.host, &obs(&[]));
    assert_eq!(logged(&w.host, "open"), 0, "not at once: a close in the app may be taking its row away");
    let due = p.next.expect("due when the grace ends");
    assert!(due <= Instant::now() + OPEN_GRACE, "{due:?}");
    let mut waits = Vec::new();
    for _ in 0..OPEN_TRIES {
        p.gone.insert(Ident::Sid(79), Instant::now() - OPEN_GRACE * 2);
        if let Some(t) = p.tries.get_mut(&Ident::Sid(79)) {
            t.next = Instant::now();
        }
        // the rows are read again after the grace, then the open runs on the keeper's thread
        until("the open to be tried", || {
            settled(&mut p, &w.host, &obs(&[]));
            p.tries.get(&Ident::Sid(79)).filter(|t| t.failed as usize > waits.len()).copied()
        });
        waits.push(p.tries[&Ident::Sid(79)].next.saturating_duration_since(Instant::now()));
    }
    assert_eq!(logged(&w.host, "open"), OPEN_TRIES as usize);
    for (i, w) in waits.iter().take(OPEN_TRIES as usize - 1).enumerate() {
        let want = OPEN_AGAIN * 2u32.pow(i as u32);
        assert!(*w <= want && *w > want - Duration::from_secs(5), "try {i}: {w:?}, want {want:?}");
    }
    assert_eq!(logged(&w.host, "open_given_up"), 1);
    p.gone.insert(Ident::Sid(79), Instant::now() - OPEN_GRACE * 2);
    p.tries.get_mut(&Ident::Sid(79)).unwrap().next = Instant::now();
    settled(&mut p, &w.host, &obs(&[]));
    assert_eq!(p.next, None, "given up: nothing due until an event");
    assert_eq!(p.tick_due(), TickDue::Event);
    // a pane.keep is such an event: the tick is due on its cadence and tries again
    p.changes = p.changes.wrapping_add(1);
    assert_eq!(p.tick_due(), TickDue::Cadence);
    settled(&mut p, &w.host, &obs(&[]));
    assert!(p.tries.is_empty());
    until("the open to be tried after the keep", || {
        settled(&mut p, &w.host, &obs(&[]));
        (logged(&w.host, "open") > OPEN_TRIES as usize).then_some(())
    });
}

#[test]
fn a_pane_opened_again_is_bound_to_its_own_row_of_two_alike() {
    let w = world("kept-rebind");
    let bare = |sid| Kept { name: None, cwd: "/w/same".into(), agent: "kimi".into(), profile: None, model: None, sid: Some(sid), extra: Default::default() };
    kept_panes::keep(bare(91)).unwrap();
    kept_panes::keep(bare(92)).unwrap();
    let mut p = plugin(&w.host);
    p.io.as_ref().unwrap().settle();
    // the second row's pane comes back as 900, then the first row's as
    // 901; the core has made their sessions when an open returns
    session_dir(900);
    session_dir(901);
    let io = p.io.as_ref().unwrap();
    assert!(io.open(Ident::Sid(92), &bare(92), Arc::new(|_| Ok(900))));
    io.settle();
    let sids: Vec<_> = kept_panes::read().iter().map(|k| k.sid).collect();
    assert_eq!(sids, vec![Some(91), Some(900)], "the row it was opened for, not the first alike");
    assert!(io.open(Ident::Sid(91), &bare(91), Arc::new(|_| Ok(901))));
    io.settle();
    let sids: Vec<_> = kept_panes::read().iter().map(|k| k.sid).collect();
    assert_eq!(sids, vec![Some(901), Some(900)]);
    // each opened once: no row is left to open again
    settled(&mut p, &w.host, &obs(&[900, 901]));
    assert!(p.opened_here.contains(&900) && p.opened_here.contains(&901));
    assert!(p.gone.is_empty(), "{:?}", p.gone);
    assert_eq!(logged(&w.host, "open"), 0);
}

#[test]
fn a_pane_opened_again_whose_bind_fails_stands_for_its_row_until_the_bind_is_written() {
    let w = world("kept-bindfail");
    kept_panes::keep(kimi_row(Some(95))).unwrap();
    let mut p = plugin(&w.host);
    p.io.as_ref().unwrap().settle();
    // the kept panes' lock cannot be taken: every write fails
    let lock = marspot_term::paths::state_root().join("kept-panes.lock");
    std::fs::remove_file(&lock).unwrap();
    std::fs::create_dir(&lock).unwrap();
    session_dir(950);
    let io = p.io.as_ref().unwrap();
    assert!(io.open(Ident::Sid(95), &kimi_row(Some(95)), Arc::new(|_| Ok(950))));
    io.settle();
    assert_eq!(kept_panes::read()[0].sid, Some(95), "not written");
    for _ in 0..3 {
        settled(&mut p, &w.host, &obs(&[950]));
    }
    assert_eq!(p.rows[0].sid, Some(950), "the pane opened for it stands for the row");
    assert!(p.gone.is_empty() && logged(&w.host, "open") == 0, "and it is not opened again");
    std::fs::remove_dir(&lock).unwrap();
    until("the bind to be written", || (kept_panes::read()[0].sid == Some(950)).then_some(()));
    settled(&mut p, &w.host, &obs(&[950]));
    assert!(p.io.as_ref().unwrap().found().pending.is_empty());
}

#[test]
fn a_kept_pane_typed_into_is_left_and_marked_also_by_the_next_shell_process() {
    let w = world("kept-typed");
    session_dir(83);
    kept_panes::keep(kimi_row(Some(83))).unwrap();
    let mut p = plugin(&w.host);
    settled(&mut p, &w.host, &obs(&[]));
    let rows = p.rows.clone();
    let text = p.touched.note(83, young_shell(), |s| rows.iter().any(|r| r.sid == Some(s))).unwrap();
    p.io.as_ref().unwrap().write_touched(p.touched.path().unwrap().clone(), text);
    p.io.as_ref().unwrap().settle();
    // a new shell process: the control hub's record of input is gone
    let mut next = plugin(&w.host);
    next.opened_here.insert(83);
    settled(&mut next, &w.host, &obs(&[83]));
    assert!(w.host.sent.lock().unwrap().is_empty(), "the person's pane is not typed into");
    assert_eq!(state::marks(), vec![83], "and it is marked");
    assert_eq!(logged(&w.host, "left_alone"), 1);
    // another shell in the pane was not typed into
    let mut fresh = obs(&[83]);
    fresh.sessions[0].shell = Some(ProcId { pid: 4343, ..young_shell() });
    settled(&mut next, &w.host, &fresh);
    assert_eq!(w.host.sent.lock().unwrap().len(), 1, "its agent is started");
    assert!(state::marks().is_empty());
}

/// A kept pane's agent starts with the flags kept for that pane.
#[test]
fn a_kept_pane_s_agent_starts_with_the_pane_s_flags() {
    let w = world("kept-flags");
    log_in(Agent::Codex, &w.dir.join("home/.codex-profile-2"), "two");
    session_dir(78);
    let row = Kept { name: Some("cfo".into()), cwd: "/w/roles/cfo".into(), agent: "codex".into(), profile: Some(2), model: Some("gpt-5.5".into()), sid: Some(78), extra: Default::default() };
    kept_panes::keep(row).unwrap();
    crate::plugins::handoff::launch_flags::give(78, crate::plugins::handoff::Agent::Codex, vec!["--add-dir".into(), "/w/shared".into()]);
    let mut p = plugin(&w.host);
    p.opened_here.insert(78);
    settled(&mut p, &w.host, &obs(&[78]));
    let line = w.host.sent.lock().unwrap()[0].1.clone();
    assert!(line.contains("codex -m gpt-5.5 --add-dir /w/shared"), "{line}");
}

/// A kept pane whose account nobody is logged in to is not started
/// there, where its agent would stop at the login screen; the same
/// keeper asks again on a growing wait, says so once, and starts it once
/// the login is written.
#[test]
fn a_kept_pane_on_an_account_without_a_login_waits_for_one() {
    let w = world("kept-no-login");
    let three = w.dir.join("home/.kimi-code-profile-3");
    log_out(Agent::Kimi, &three);
    session_dir(79);
    kept_panes::keep(kimi_row(Some(79))).unwrap();
    let mut p = plugin(&w.host);
    p.opened_here.insert(79);
    settled(&mut p, &w.host, &obs(&[79]));
    assert!(w.host.sent.lock().unwrap().is_empty(), "nothing typed for an account nobody is logged in to");
    let first = p.unusable[&79];
    assert_eq!(first.gap, ACCOUNT_AGAIN);
    assert_eq!(p.next, Some(first.next), "a tick when the wait ends, not on every walk");
    // passes before the wait ends ask nothing of the keeper's thread
    for _ in 0..3 {
        settled(&mut p, &w.host, &obs(&[79]));
    }
    assert!(p.building.is_none() && p.unusable[&79].next == first.next);
    // past each wait it asks again and waits twice as long, up to the cap
    let mut gaps = Vec::new();
    for _ in 0..6 {
        p.unusable.get_mut(&79).unwrap().next = Instant::now();
        settled(&mut p, &w.host, &obs(&[79]));
        gaps.push(p.unusable[&79].gap.as_secs());
    }
    assert_eq!(gaps, [120, 240, 480, 900, 900, 900]);
    assert!(w.host.sent.lock().unwrap().is_empty());
    assert_eq!(logged(&w.host, "account_not_usable"), 1, "said once while it waits");
    assert_eq!(logged(&w.host, "no_line"), 0);
    log_in(Agent::Kimi, &three, "three");
    p.unusable.get_mut(&79).unwrap().next = Instant::now();
    settled(&mut p, &w.host, &obs(&[79]));
    assert_eq!(w.host.sent.lock().unwrap().len(), 1, "started once the login is there, by the same keeper");
    assert!(p.unusable.is_empty());
    settled(&mut p, &w.host, &obs(&[79]));
    assert_eq!(w.host.sent.lock().unwrap().len(), 1, "once");
    assert_eq!(logged(&w.host, "account_not_usable"), 1);
}

/// A kept pane with no account of its own gets one picked under the
/// accounts lock; the tick hands that to the keeper's thread and never
/// waits on the lock itself.
#[test]
fn a_start_that_picks_its_account_never_holds_up_the_tick() {
    let w = world("kept-pick");
    session_dir(84);
    kept_panes::keep(Kept { profile: None, ..kimi_row(Some(84)) }).unwrap();
    let d = crate::plugins::claudecode::quota::helper_pick::leases::dir().unwrap();
    let lock = marspot_accounts::FileLock::pick(d).unwrap();
    let mut p = plugin(&w.host);
    p.opened_here.insert(84);
    p.io.as_ref().unwrap().settle();
    let t = Instant::now();
    p.look(&w.host, &obs(&[84]));
    assert!(t.elapsed() < Duration::from_secs(1), "the tick waited {:?}", t.elapsed());
    assert!(p.building.is_some(), "the start is being made on the keeper's thread");
    drop(lock);
    settled(&mut p, &w.host, &obs(&[84]));
    assert!(p.building.is_none());
    assert_eq!(w.host.sent.lock().unwrap().len() + logged(&w.host, "no_line"), 1, "the start came to something once");
}
