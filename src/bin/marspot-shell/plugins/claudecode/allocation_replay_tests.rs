//! The dry run's replay: every `would_move` line the shell writes,
//! fed back to the pure decision, comes out the same, and the view the
//! main thread acts on carries the same decision for each resting pane.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::*;
use crate::plugins::allocation::{Class, waste};
use crate::plugins::allocation::replay::replay;
use crate::plugins::claudecode::allocation_inputs::{AccountIn, PaneIn, Snapshot};
use crate::plugins::claudecode::allocation_view::View;

const NOW: i64 = 1_795_530_644;
const H: i64 = 3600;
/// The fleet's cap of switches a day the default profile sets.
const FLEET: usize = marspot_agent::sched::level2::Limits::BALANCED.fleet_per_day;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("marspot-alloc-replay-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    d
}

fn would_moves(d: &Path) -> Vec<(u64, String)> {
    let mut names: Vec<PathBuf> = fs::read_dir(d).map(|r| r.map(|e| e.unwrap().path()).collect()).unwrap_or_default();
    names.sort();
    names
        .iter()
        .flat_map(|p| fs::read_to_string(p).unwrap().lines().map(str::to_string).collect::<Vec<_>>())
        .filter(|l| l.split('\t').nth(3) == Some("would_move"))
        .map(|l| (l.split('\t').nth(2).unwrap().parse().unwrap(), l.split('\t').nth(6).unwrap().to_string()))
        .collect()
}

fn account(profile: u8, week_used: f64, fable_used: f64, renews_h: i64) -> AccountIn {
    let at = NOW + renews_h * H;
    AccountIn { profile, week_used, fable_used: Some(fable_used), fable_known: true, week_renews: at, fable_renews: at, open: true, measured_at: NOW, supply: Vec::new(), five: None }
}

fn pane(sid: u64, profile: u8, class: Class, resting: bool, out: bool) -> PaneIn {
    PaneIn { sid, profile, number: profile, class, marked_at: None, refused_at: None, resting, helper: false, out, transcript: None, session: None, cwd: None }
}

/// Every account a pane might go to and every pane on them, watched
/// two and a half hours and then decided: past the cooldown after a
/// binding, short of the half-life that makes a speed measured.
fn run(name: &str, accounts: Vec<AccountIn>, panes: Vec<PaneIn>) -> (Vec<(u64, String)>, Option<View>) {
    let d = dir(name);
    let mut a = Allocation::new(d.clone());
    let live: Vec<u64> = panes.iter().map(|p| p.sid).collect();
    let at = |now: i64| {
        let mut accounts = accounts.clone();
        for ac in &mut accounts {
            ac.measured_at = now;
        }
        Snapshot { now, feed_at: Some(now), accounts, panes: panes.clone(), live: live.clone(), refused_five: Vec::new() }
    };
    a.observe(&at(NOW - 9000));
    a.observe(&at(NOW));
    let out = (would_moves(&d), a.view.take());
    fs::remove_dir_all(&d).unwrap();
    out
}

#[test]
fn allocation_replay_of_every_would_move_is_the_same_decision() {
    let plain = Class::Plain;
    let fable = Class::Restricted;
    let scenes = [
        // refused on a spent P1: rule (a)
        ("out", vec![account(1, 1.0, 1.0, 40), account(2, 0.3, 0.0, 60)], vec![pane(1, 1, plain, false, true)]),
        // P1's week will lapse; on P2 the plain pane eats the week its
        // two Fable panes need, whose window lapses: it leaves for P1
        (
            "plan",
            vec![account(1, 0.1, 1.0, 50), account(2, 0.8, 0.0, 100)],
            vec![pane(1, 2, plain, true, false), pane(2, 2, fable, false, false), pane(3, 2, fable, false, false)],
        ),
        // P1 runs out within the hour: the faster of its two panes leaves
        ("leave", vec![account(1, 0.995, 1.0, 60), account(2, 0.3, 1.0, 90)], vec![pane(1, 1, plain, true, false), pane(2, 1, plain, true, false)]),
        // what Fable will not take on P1 is gone: the plain pane leaves it
        (
            "u_out",
            vec![account(1, 0.94, 0.0, 100), account(2, 0.5, 1.0, 120)],
            vec![pane(1, 1, plain, true, false), pane(2, 1, fable, false, false), pane(3, 1, fable, false, false)],
        ),
    ];
    let mut whys = BTreeSet::new();
    for (name, accounts, panes) in scenes {
        let (lines, view) = run(name, accounts, panes);
        assert!(!lines.is_empty(), "{name}: a would-move: {view:?}");
        let view = view.expect("a feed, a view");
        for (sid, detail) in &lines {
            let to: u8 = detail.split(' ').find_map(|w| w.strip_prefix("to=P")).unwrap().parse().unwrap();
            let why = detail.split(' ').find_map(|w| w.strip_prefix("why=")).unwrap();
            assert_eq!(replay(detail).unwrap().map(|(t, w)| (t, w.word())), Some((to, why)), "{name}: {detail}");
            if why != "out" {
                let (t, w, inputs) = view.rest.get(sid).expect("the view carries it");
                assert_eq!((*t, w.word()), (to, why), "{name}");
                assert_eq!(&replay(&format!("{}{}", inputs.encode(), view.rule.words())).unwrap(), &Some((*t, *w)), "{name}");
            }
            whys.insert(why.to_string());
        }
    }
    assert_eq!(whys.into_iter().collect::<Vec<_>>(), ["lapse-boundary", "out"]);
}

/// P1's week will lapse; on P2 the resting plain panes `plain` eat the
/// week P2's two busy Fable panes need.
fn leaving(now: i64, plain: &[(u64, bool)]) -> Snapshot {
    let mut panes: Vec<PaneIn> = plain.iter().map(|(sid, resting)| pane(*sid, 2, Class::Plain, *resting, false)).collect();
    panes.extend([pane(90, 2, Class::Restricted, false, false), pane(91, 2, Class::Restricted, false, false)]);
    Snapshot {
        now,
        feed_at: Some(now),
        accounts: vec![account(1, 0.1, 1.0, 50), account(2, 0.8, 0.0, 100)].into_iter().map(|mut ac| { ac.measured_at = now; ac }).collect(),
        live: panes.iter().map(|p| p.sid).collect(),
        panes,
        refused_five: Vec::new(),
    }
}

/// The view's resting moves are this scan's only: what it decided and
/// nothing older, so it does not grow with the session.
#[test]
fn allocation_view_holds_this_scans_resting_moves_only() {
    let d = dir("bounded");
    let mut a = Allocation::new(d.clone());
    a.observe(&leaving(NOW - 9000, &[(1, true)]));
    a.observe(&leaving(NOW, &[(1, true)]));
    assert_eq!(a.view.take().map(|v| v.rest.len()), Some(1));
    a.observe(&leaving(NOW + 60, &[(1, false)]));
    assert_eq!(a.view.take().map(|v| v.rest.len()), Some(0), "busy now: nothing to act on");
    fs::remove_dir_all(&d).unwrap();
}


fn moved(sid: u64, at: i64) -> crate::plugins::claudecode::allocation_events::Event {
    crate::plugins::claudecode::allocation_events::Event { at, sid, kind: "moved".into(), profile: Some(1), class: "plain".into(), detail: "from=P2 why=waste".into() }
}

/// Live, a resting move decided holds no slot of the day: with one move
/// left, both panes that would leave are decided, and when the main
/// thread acts on the scan and moves neither (held at the pane), the next
/// scan decides both again: a decision held back holds nothing.
#[test]
fn allocation_live_a_decision_held_back_holds_no_slot_of_the_day() {
    let d = dir("daycap-held");
    let mut a = Allocation::new(d.clone());
    a.live = true;
    let both = [(1, true), (2, true)];
    a.observe(&leaving(NOW - 9000, &both));
    a.day_moves.extend(std::iter::repeat_n(NOW - 600, waste::PARAMS.per_day - 1));
    a.observe(&leaving(NOW, &both));
    let view = a.view.take().expect("a view");
    assert_eq!(view.rest.len(), 2, "{:?}", view.rest);
    assert_eq!(a.day_pending.len(), 0, "decided, not handed over");
    let (scan, left) = a.hand_over(Some(&view), &[], FLEET);
    assert_eq!(left.rest, 1, "the pass acting on it may make one of the two");
    assert_eq!(a.day_pending.len(), 2, "handed over: on their way");
    super::super::allocation_handover::swept(scan);
    for at in [NOW + 60, NOW + 120] {
        a.observe(&leaving(at, &both));
        assert_eq!(a.day_pending.len(), 0, "acted on, nothing made: nothing held");
        let view = a.view.take().expect("a view");
        assert_eq!(view.rest.len(), 2, "still one slot left at {at}");
        let scan = a.hand_over(Some(&view), &[], FLEET).0;
        super::super::allocation_handover::swept(scan);
    }
    assert_eq!(a.day_moves.len(), waste::PARAMS.per_day - 1);
    fs::remove_dir_all(&d).unwrap();
}

/// Live, a move handed to the main thread and not yet answered holds one
/// slot, one per pane however often it is handed over; its `moved` line
/// then counts it once, and the one the main thread held back holds
/// nothing once it has acted on the scan.
#[test]
fn allocation_live_a_move_on_its_way_holds_one_slot_until_its_line_counts_it() {
    let d = dir("daycap-flight");
    let mut a = Allocation::new(d.clone());
    a.live = true;
    let both = [(1, true), (2, true)];
    a.observe(&leaving(NOW - 9000, &both));
    a.day_moves.extend(std::iter::repeat_n(NOW - 600, waste::PARAMS.per_day - 1));
    a.observe(&leaving(NOW, &both));
    let view = a.view.take().expect("a view");
    let first = a.hand_over(Some(&view), &[], FLEET).0;
    let again = a.hand_over(Some(&view), &[], FLEET).0;
    assert_eq!(a.day_pending.len(), 2, "one slot per pane");
    // the main thread has not acted yet: the next scan sees the day full
    a.observe(&leaving(NOW + 60, &both));
    assert_eq!(a.day_pending.len(), 2);
    assert_eq!(a.view.take().map(|v| v.rest.len()), Some(0), "no slot left while two are on their way");
    // it moved pane 1 and held pane 2 back
    a.events.append(&moved(1, NOW + 61)).unwrap();
    super::super::allocation_handover::swept(first.max(again));
    a.count_made(NOW + 62);
    assert_eq!((a.day_moves.len(), a.day_pending.len()), (waste::PARAMS.per_day, 0));
    a.count_made(NOW + 63);
    assert_eq!(a.day_moves.len(), waste::PARAMS.per_day, "counted once");
    fs::remove_dir_all(&d).unwrap();
}
