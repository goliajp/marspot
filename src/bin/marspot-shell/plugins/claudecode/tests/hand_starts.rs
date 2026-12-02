//! A claude a person started in a pane by hand stays where it started
//! (the switch rules' P1 column), replayed on the shape of pane 437: a
//! claude typed at the shell on an account whose week is spent, the
//! person logging in there.  Its own model refused after the start, or
//! another process in its place, ends that; a pane marspot holds (P5)
//! is not moved either.

use super::super::manual_pick::{By, Picks};
use super::*;

fn now() -> i64 {
    SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64
}

fn said(host: &FakeHost, sid: u64, event: &str) -> usize {
    let tag = format!("sid={sid} ");
    host.logged.lock().unwrap().iter().filter(|(e, l)| e == event && l.contains(&tag)).count()
}

fn rule_said(host: &FakeHost, sid: u64, what: &str) -> bool {
    let tag = format!("sid={sid} ");
    host.logged.lock().unwrap().iter().any(|(e, l)| e == "svc.switch.rule" && l.contains(&tag) && l.contains(what))
}

fn person_said(host: &FakeHost, sid: u64, what: &str) -> bool {
    let tag = format!("sid={sid} ");
    host.logged.lock().unwrap().iter().any(|(e, l)| e == "svc.switch.person" && l.contains(&tag) && l.contains(what))
}

fn rebalance_off() {
    marspot::settings::set_for_test(marspot::settings::Settings { cc_rebalance: marspot::settings::Rebalance::Off, ..Default::default() });
}

/// P1 is out, P2 has room; the pane is on P1.
fn setup(tag: &str, sid: u64) -> (TestHome, FakeHost, ClaudecodePlugin) {
    let home = quota_home(tag);
    rebalance_off();
    let host = FakeHost::new(home.join("state"));
    // the hook's record of the model, which a pane needs to be judged at all
    fs::write(model_push_dir().join(format!("u-{sid}")), "opus-5-5\n/t/x.jsonl\nmedium\npids=1\nid=claude-opus-5-5\n").unwrap();
    let plugin = stranded_plugin(pane_on_p1(&home, &format!("u-{sid}")), sid);
    (home, host, plugin)
}

fn started_here(plugin: &mut ClaudecodePlugin, host: &FakeHost, sid: u64, at: i64) -> pidtree::ProcId {
    let id = plugin.last_meta[&sid].claude;
    plugin.started_by_hand(host, sid, id, at, 1, "shell");
    id
}

#[test]
fn a_claude_started_by_hand_on_a_spent_account_is_not_told_to_move() {
    // without the start by hand, the spent account moves it
    {
        let (_home, host, mut control) = setup("hand-control", 4_371);
        sweep_after_notice(&mut control, &host, &mut scan_of(4_371, CcActivity::AwaitingUser));
        assert_eq!(said(&host, 4_371, "quota.moving.told"), 1, "{:?}", host.logged.lock().unwrap());
        assert!(rule_said(&host, 4_371, "row=A1 col=P0 verdict=countdown"));
    }

    let (_home, host, mut plugin) = setup("hand-437", 78);
    let at = now() - 2;
    started_here(&mut plugin, &host, 78, at);
    assert_eq!(said(&host, 78, "svc.switch.person"), 1);
    // the login takes longer than the notice's minute
    for _ in 0..3 {
        sweep_after_notice(&mut plugin, &host, &mut scan_of(78, CcActivity::AwaitingUser));
    }
    assert_eq!(said(&host, 78, "quota.moving.told"), 0, "{:?}", host.logged.lock().unwrap());
    assert_eq!(said(&host, 78, "quota.moving"), 0);
    assert!(host.submitted.lock().unwrap().is_empty(), "not moved");
    assert!(rule_said(&host, 78, &format!("row=A1 col=P1 verdict=hold why=started_by_hand since={at} from=P1")), "{:?}", host.logged.lock().unwrap());
    assert_eq!(said(&host, 78, "svc.switch.rule"), 1, "a judgement is said once while it stands");
    let protected: Vec<String> = host.logged.lock().unwrap().iter().filter(|(e, _)| e == "svc.switch.protected").map(|(_, l)| l.clone()).collect();
    assert_eq!(protected.len(), 1, "said when the count changes: {protected:?}");
    assert!(protected[0].starts_with("p1=1 p2=0"), "{protected:?}");
    let facts = plugin.alloc_moved.log().read_since(at - 10, now() + 10);
    assert!(facts.iter().any(|e| e.sid == 78 && e.kind == "started_by_hand" && e.profile == Some(1) && e.detail.contains("source=shell")), "{facts:?}");
}

#[test]
fn a_refusal_of_its_model_after_the_start_ends_the_hold() {
    let (_home, host, mut plugin) = setup("hand-lift", 79);
    started_here(&mut plugin, &host, 79, now() - 30);
    let refused = |at| Some(quota::Refusal { at, model: "opus-5-5".into(), logged_out: false, window: quota::Window::Week });
    // refused before the start: the conversation it resumed, not this claude
    plugin.last_meta.get_mut(&79).unwrap().refused_at = refused(now() - 600);
    sweep_after_notice(&mut plugin, &host, &mut scan_of(79, CcActivity::AwaitingUser));
    assert!(host.submitted.lock().unwrap().is_empty());

    plugin.last_meta.get_mut(&79).unwrap().refused_at = refused(now());
    sweep_after_notice(&mut plugin, &host, &mut scan_of(79, CcActivity::AwaitingUser));
    assert_eq!(said(&host, 79, "quota.pick_lifted"), 1, "{:?}", host.logged.lock().unwrap());
    assert_eq!(host.submitted.lock().unwrap().len(), 1, "moved for the refusal");
    assert!(rule_said(&host, 79, "row=A1 col=P0 verdict=countdown"));
    assert!(person_said(&host, 79, "col=P1 on=0 why=refused"), "{:?}", host.logged.lock().unwrap());
}

#[test]
fn the_hold_ends_when_another_process_takes_the_pane() {
    let (_home, host, mut plugin) = setup("hand-exit", 80);
    let id = started_here(&mut plugin, &host, 80, now());
    assert!(matches!(plugin.picks.held(80), Some((By::Hand(h), _)) if h == id));
    plugin.last_meta.get_mut(&80).unwrap().claude = pidtree::ProcId { pid: id.pid + 1, start_us: id.start_us + 1 };
    sweep_after_notice(&mut plugin, &host, &mut scan_of(80, CcActivity::AwaitingUser));
    assert!(host.logged.lock().unwrap().iter().any(|(e, l)| e == "quota.pick_lifted" && l.contains("started there by hand is gone")));
    assert!(plugin.picks.held(80).is_none());
    assert!(person_said(&host, 80, "col=P1 on=0 why=exited"), "{:?}", host.logged.lock().unwrap());
    assert_eq!(said(&host, 80, "quota.moving.told"), 1, "judged as any other pane");
}

#[test]
fn the_hold_survives_the_shell_restarting_and_an_older_file_reads_as_picks() {
    let (home, host, mut plugin) = setup("hand-reload", 81);
    let at = now() - 5;
    let id = started_here(&mut plugin, &host, 81, at);
    let mut again = stranded_plugin(pane_on_p1(&home, "u-81"), 81);
    again.load_picks(&host);
    assert_eq!(again.picks.held(81), Some((By::Hand(id), at)));
    sweep_after_notice(&mut again, &host, &mut scan_of(81, CcActivity::AwaitingUser));
    assert!(host.submitted.lock().unwrap().is_empty());

    // a line an older build wrote: no eighth field
    let old = Picks::decode("5\t100\t1\t2\t-\t-\t-\n6\t100\n");
    assert_eq!(old.held(5), Some((By::Pick, 100)));
    assert_eq!(old.held(6), Some((By::Pick, 100)));
    assert!(Picks::decode("7\t100\t1\t2\t-\t-\t-\thand:x\n").held(7).is_none(), "a field that does not read drops the line");
}

#[test]
fn a_pane_marspot_holds_is_not_moved_until_it_is_free() {
    let (_home, host, mut plugin) = setup("hand-locked", 4_372);
    let _table = pty_op::locks::exclusive();
    pty_op::locks::publish([4_372].into_iter());
    sweep_after_notice(&mut plugin, &host, &mut scan_of(4_372, CcActivity::AwaitingUser));
    assert_eq!(said(&host, 4_372, "quota.moving.told"), 0);
    assert!(rule_said(&host, 4_372, "row=A1 col=P5 verdict=hold why=locked"), "{:?}", host.logged.lock().unwrap());
    pty_op::locks::publish(std::iter::empty());
    sweep_after_notice(&mut plugin, &host, &mut scan_of(4_372, CcActivity::AwaitingUser));
    assert_eq!(said(&host, 4_372, "quota.moving.told"), 1);
}

/// A claude that comes up in a pane marspot is moving is the move's,
/// though its launch was not claimed in time: not one a person started.
#[test]
fn a_claude_a_move_of_marspots_brings_up_is_not_started_by_hand() {
    let (_home, _host, mut plugin) = setup("hand-moving", 82);
    let _table = pty_op::locks::exclusive();
    pty_op::locks::publish(std::iter::empty());
    let old = plugin.last_meta[&82].claude;
    let new = pidtree::ProcId { pid: old.pid + 1, start_us: old.start_us + 1 };
    assert!(!plugin.marspot_moving(82, new));
    plugin.rules.cycled(82, old);
    assert!(!plugin.marspot_moving(82, old), "the move has not replaced it yet");
    assert!(plugin.marspot_moving(82, new));
    assert!(!plugin.marspot_moving(82, new), "used up by the first new claude");
    pty_op::locks::publish([82].into_iter());
    assert!(plugin.marspot_moving(82, new), "the queue holds the pane");
    pty_op::locks::publish(std::iter::empty());
}

/// A claude started long before it is first seen (one already running
/// across a day boundary) is recorded now, in today's file, with the
/// time it started as when it happened: a reader of the new lines
/// finds it.
#[test]
fn a_start_is_filed_by_when_it_was_recorded() {
    let (_home, host, mut plugin) = setup("hand-filed", 83);
    let started = now() - 3 * 86_400;
    started_here(&mut plugin, &host, 83, started);
    let facts = plugin.alloc_moved.log().read_since(now() - 60, now() + 60);
    let fact = facts.iter().find(|e| e.sid == 83 && e.kind == "started_by_hand").expect("filed today");
    assert!(fact.detail.contains(&format!("occurred_at={started} ")), "{fact:?}");
    let then = plugin.alloc_moved.log().read_since(started - 60, started + 60);
    assert!(!then.iter().any(|e| e.sid == 83), "not in the day it started");
    assert_eq!(plugin.picks.held(83).map(|(_, at)| at), Some(started), "the hold counts from the start");
}

/// A pane a person handed to claude from another agent's menu (M4) is a
/// pick of the account handed to: the spent account does not move it.
#[test]
fn a_pane_handed_to_claude_by_hand_is_held_as_a_pick() {
    use crate::plugins::handoff::{handed, Agent};
    let (_home, host, mut plugin) = setup("hand-handed", 84);
    handed::handed(handed::Handed { sid: 84, to: Agent::Claude, profile: 1, at: now() });
    sweep_after_notice(&mut plugin, &host, &mut scan_of(84, CcActivity::AwaitingUser));
    assert_eq!(said(&host, 84, "svc.switch.handed"), 1, "{:?}", host.logged.lock().unwrap());
    assert!(matches!(plugin.picks.held(84), Some((By::Pick, _))));
    assert_eq!(said(&host, 84, "quota.moving.told"), 0, "{:?}", host.logged.lock().unwrap());
    assert!(host.submitted.lock().unwrap().is_empty(), "not moved");
    assert!(rule_said(&host, 84, "row=A1 col=P2 verdict=hold why=picked"), "{:?}", host.logged.lock().unwrap());
}
