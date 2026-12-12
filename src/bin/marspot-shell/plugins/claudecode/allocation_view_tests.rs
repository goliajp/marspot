//! The main thread's choices through the allocation core: a refused
//! pane, a badge click, a pane leaving early.  These replace the old
//! ranking's tests (`better_home`,
//! `best_profile` for Claude).


use marspot::cc_usage::{CcAccount, CcModelLimit, CcUsage};

use super::*;
use crate::plugins::allocation::replay::replay;
use crate::plugins::allocation::{FIVE_H, FiveHour};
use crate::plugins::claudecode::allocation_inputs::{PaneIn, accounts_of};
use crate::plugins::claudecode::rooms::rooms_for;

const NOW: i64 = 1_795_158_300;

fn row(n: u8, status: &str, u7: f64, reset: i64, fable: f64) -> CcAccount {
    CcAccount {
        name: format!("Claude {n}"),
        email: format!("p{n}"),
        status: status.into(),
        util_5h: None,
        util_7d: Some(u7),
        reset_5h: None,
        reset_7d: Some(reset),
        model_limits: vec![CcModelLimit { label: "Fable".into(), util: Some(fable), reset: Some(reset), span_secs: Some(604_800) }],
        collected_at: NOW - 5,
        limits_as_of: None,
        as_of_5h: None,
        as_of_7d: None,
        tier: "default_claude_max_20x".into(),
        login: Default::default(),
        read_at_profile: None,
        account_id: None,
    }
}

fn pane(sid: u64, profile: u8, class: Class) -> PaneIn {
    PaneIn { sid, profile, number: profile, class, marked_at: None, refused_at: None, resting: true, helper: false, out: false, transcript: None, session: None, cwd: None }
}

/// The view and the rooms of `feed`, with `panes` on it.
fn scene(feed: Vec<CcAccount>, panes: Vec<PaneIn>) -> (View, Vec<(u8, Room)>) {
    let ids: Vec<u8> = feed.iter().map(|a| a.email[1..].parse().unwrap()).collect();
    let mails: Vec<(u8, Option<String>)> = ids.iter().map(|p| (*p, Some(format!("p{p}")))).collect();
    let usage = CcUsage { generated_at: NOW, accounts: feed };
    let rooms = rooms_for(&ids, &usage.accounts, |p| Some(format!("p{p}")), NOW);
    let live = panes.iter().map(|p| p.sid).collect();
    let snap = Snapshot { now: NOW, feed_at: Some(NOW), accounts: accounts_of(&mails, &[], &usage, NOW), panes, live, refused_five: Vec::new() };
    (View::of_defaults(&snap), rooms)
}

/// Three accounts: P3's Fable is spent, its week at 99% and refusing.
/// A refused Opus pane on P8 goes to P5, never to P3, though P3 renews
/// first.
#[test]
fn allocation_view_refused_pane_never_goes_to_an_account_that_is_out() {
    let feed = vec![
        row(3, "rejected", 0.99, 1_795_323_599, 1.00),
        row(5, "allowed", 0.00, 1_795_658_399, 0.00),
        row(8, "allowed", 0.61, 1_795_582_799, 0.67),
    ];
    let (view, rooms) = scene(feed, vec![pane(1, 8, Class::Plain)]);
    let (to, inputs) = view.must_move(&rooms, 1, 8, Class::Plain);
    assert_eq!(to, Move::To(5));
    // what chose it, fed back, chooses the same
    let line = inputs.unwrap().encode();
    assert_eq!(replay(&line).unwrap().map(|(t, _)| t), Some(5));
}

/// An account the main thread has seen refuse since the feed was
/// written is shut for the choice, though the view still reads it open.
#[test]
fn allocation_view_lays_the_main_threads_refusals_over_the_feed() {
    let feed = vec![row(1, "allowed", 0.30, NOW + 50 * 3600, 0.0), row(2, "allowed", 0.30, NOW + 60 * 3600, 0.0), row(3, "allowed", 0.30, NOW + 90 * 3600, 0.0)];
    let (view, mut rooms) = scene(feed, vec![pane(1, 1, Class::Plain)]);
    assert_eq!(view.must_move(&rooms, 1, 1, Class::Plain).0, Move::To(2), "the earliest renewal short of its target");
    if let Room::Known { status, .. } = &mut rooms[1].1 {
        *status = "rejected".into();
    }
    assert_eq!(view.must_move(&rooms, 1, 1, Class::Plain).0, Move::To(3));
    rooms[2].1 = Room::Unknown;
    assert_eq!(view.must_move(&rooms, 1, 1, Class::Plain).0, Move::Hold(ALL_OUT), "an unknown account is no target");
    assert_eq!(view.must_move(&rooms[..1], 1, 1, Class::Plain).0, Move::Hold(NOWHERE), "one account");
}

/// A Fable pane refused goes only where Fable is left; with Fable
/// spent everywhere else it stays, and is not given another model.
#[test]
fn allocation_view_fable_pane_goes_only_where_fable_is_left() {
    let feed = vec![row(1, "allowed", 0.30, NOW + 50 * 3600, 1.0), row(2, "allowed", 0.30, NOW + 40 * 3600, 1.0), row(3, "allowed", 0.50, NOW + 90 * 3600, 0.2)];
    let (view, rooms) = scene(feed, vec![pane(1, 1, Class::Restricted)]);
    assert_eq!(view.must_move(&rooms, 1, 1, Class::Restricted).0, Move::To(3), "P2 renews first but its Fable is spent");
    assert_eq!(view.must_move(&rooms[..2], 1, 1, Class::Restricted).0, Move::Hold(ALL_OUT));
}

/// A refused plain pane is not held back for the Fable panes: with only
/// P2 left it goes there, as a badge click sends it.
#[test]
fn allocation_view_refused_plain_pane_and_badge_click_go_where_there_is_room() {
    let feed = vec![row(1, "rejected", 1.0, NOW + 50 * 3600, 1.0), row(2, "allowed", 0.94, NOW + 100 * 3600, 0.9)];
    let panes = vec![pane(1, 1, Class::Plain), pane(2, 1, Class::Restricted), pane(3, 1, Class::Restricted), pane(4, 1, Class::Restricted)];
    let (view, rooms) = scene(feed, panes);
    assert_eq!(view.must_move(&rooms, 1, 1, Class::Plain).0, Move::To(2));
    assert_eq!(view.by_hand(&rooms, 1, 1, Class::Plain, None).map(|(t, _)| t), Some(2));
}

/// Leaving early ranks by the one objective among the accounts it is
/// handed, near ties to the earlier renewal,
/// and the panes sent this pass count where they went.
#[test]
fn allocation_view_leaving_early_ranks_among_the_lasting_and_counts_placed_panes() {
    let feed = vec![row(1, "allowed", 0.99, NOW + 50 * 3600, 1.0), row(2, "allowed", 0.30, NOW + 60 * 3600, 1.0), row(3, "allowed", 0.30, NOW + 90 * 3600, 1.0)];
    let (mut view, rooms) = scene(feed, vec![pane(1, 1, Class::Plain), pane(2, 1, Class::Plain)]);
    assert_eq!(view.rank_among(&rooms, 1, 1, Class::Plain, &[2, 3]).map(|(t, _)| t), Some(2));
    assert_eq!(view.rank_among(&rooms, 1, 1, Class::Plain, &[3]).map(|(t, _)| t), Some(3), "only what it is handed");
    assert_eq!(view.rank_among(&rooms, 1, 1, Class::Plain, &[]).map(|(t, _)| t), None);
    view.placed(1, 2);
    assert_eq!(view.panes.iter().find(|p| p.0 == 1).map(|p| p.1), Some(2));
}

/// A badge click between scans reads the accounts now and the panes as
/// the last scan had them.
#[test]
fn allocation_view_for_click_keeps_the_last_scans_panes() {
    let feed = vec![row(1, "allowed", 0.30, NOW + 50 * 3600, 0.0), row(2, "allowed", 0.30, NOW + 60 * 3600, 0.0)];
    let (last, _) = scene(feed.clone(), vec![pane(1, 1, Class::Plain), pane(2, 2, Class::Restricted)]);
    let mails: Vec<(u8, Option<String>)> = vec![(1, Some("p1".into())), (2, Some("p2".into()))];
    let usage = CcUsage { generated_at: NOW, accounts: feed };
    let v = View::for_click(NOW, accounts_of(&mails, &[], &usage, NOW), Some(&last));
    assert_eq!(v.panes, last.panes);
    assert_eq!(v.accounts, last.accounts);
    let none = View::for_click(NOW, accounts_of(&mails, &[], &usage, NOW), None);
    assert!(none.panes.is_empty());
}

/// The accounts as the view read them 36 s before P11's panes were told
/// to move on 2026-12-10: P1 and P6 at their last percent, renewing in
/// 5.2 h and 7.2 h; P11 and P12 shut by their five-hour windows, P12's
/// renewing in under three minutes; the rest spent.
fn herd_accounts() -> Vec<Quant> {
    let five = |renews_h: f64| Some(FiveHour { left: 0.0, renews_h, full: 0.29 });
    let q = |id: u8, r: f64, f: f64, t: f64, open: bool, five: Option<FiveHour>| Quant { id, r, f, t, tf: t, open, stale: false, window_unread: false, five };
    vec![
        q(1, 0.01, 0.345, 5.213, true, None),
        q(2, 0.0, 0.18, 71.2, false, None),
        q(3, 0.0, 0.0, 55.2, false, None),
        q(4, 0.0, 0.315, 17.2, false, None),
        q(5, 0.0, 0.06, 148.2, false, None),
        q(6, 0.01, 0.315, 7.213, true, None),
        q(7, 0.0, 0.06, 102.2, false, None),
        q(8, 0.0, 0.0, 127.2, false, None),
        q(9, 0.0, 0.0, 76.2, false, None),
        q(10, 0.0, 0.14, 109.2, false, None),
        q(11, 0.48, 0.32, 158.2, false, five(1.547)),
        q(12, 0.74, 0.35, 148.2, false, five(0.046)),
    ]
}

/// The eleven panes P11 sent away, with the speeds the scan had measured
/// (weeks an hour, Fable part) and whether each runs Fable.
const HERD: [(u64, f64, f64, bool); 11] = [
    (428, 0.015_402, 0.011_276, false),
    (432, 0.000_817, 0.0, false),
    (437, 0.006_532, 0.000_018, false),
    (479, 0.027_290, 0.021_559, true),
    (481, 0.002_152, 0.000_465, false),
    (482, 0.002_880, 0.0, false),
    (483, 0.002_635, 0.000_442, false),
    (488, 0.011_526, 0.001_764, false),
    (611, 0.008_822, 0.004_451, true),
    (614, 0.009_760, 0.001_221, false),
    (1298, 0.006_922, 0.000_342, false),
];

fn herd_class(fable: bool) -> Class {
    if fable { Class::Restricted } else { Class::Plain }
}

/// Every pane still on P11 chosen for in one pass, in order, each move
/// counted where it went before the next choice; the panes moved.
fn herd_pass(view: &mut View, rooms: &[(u8, Room)]) -> Vec<(u64, u8)> {
    let mut moved = Vec::new();
    for (sid, _, _, fable) in HERD {
        if view.panes.iter().any(|p| p.0 == sid && p.1 != 11) {
            continue;
        }
        if let (Move::To(to), _) = view.must_move(rooms, sid, 11, herd_class(fable)) {
            view.placed(sid, to);
            moved.push((sid, to));
        }
    }
    moved
}

/// No account a pane was sent to refuses any of its panes within
/// `MUST_LAST_H` hours at their speeds.
fn assert_every_target_lasts(view: &View, rooms: &[(u8, Room)], targets: &[u8]) {
    let accounts = view.judged(rooms);
    let loads = view.loads(&accounts, None);
    for t in targets {
        let i = accounts.iter().position(|q| q.id == *t).unwrap();
        let o = waste::forecast(&accounts[i], &loads[i], None, Some(KAPPA_FABLE), MUST_LAST_H);
        for c in [Class::Plain, Class::Restricted] {
            let out = o.out(c).filter(|_| loads[i].of(c) > EPS);
            assert!(out.is_none_or(|h| h >= MUST_LAST_H), "P{t} refuses its {c:?} panes after {out:?} h with {:?}", loads[i]);
        }
    }
}

/// 2026-12-10: P11's five-hour window ran out under eleven panes.  The
/// core named P1, at its last percent, for each of them (nothing else
/// was open), and they were refused there within 14-44 s, moved to P6,
/// refused again within 10 s, and moved a third time to P12 once its
/// window renewed.  A target now has to carry the pane on top of every
/// pane already sent there for `MUST_LAST_H`: on the first pass only the
/// slowest pane fits on P1 or P6 and the others wait on P11; when P12
/// opens it takes the panes its five-hour window carries, and no target
/// runs out under the panes sent to it, so none of them moves twice.
#[test]
fn allocation_view_refused_panes_go_only_where_they_last_with_the_panes_sent_before_them() {
    let feed: Vec<CcAccount> = (1..=12).map(|n| row(n, if matches!(n, 1 | 6 | 12) { "allowed" } else { "rejected" }, 0.5, NOW + 50 * 3600, 0.5)).collect();
    let (_, rooms) = scene(feed, Vec::new());
    let panes: Vec<PaneRow> = HERD.iter().map(|(sid, rate, _, fable)| (*sid, 11, herd_class(*fable), *rate, false)).collect();
    let fable = HERD.iter().map(|(sid, _, a, _)| (*sid, *a)).collect();
    let mut view = View { accounts: herd_accounts(), b_f: 0.041_97, b_n: 0.058_44, panes, rest: IdMap::default(), rule: Rule::waste(0), tokens: IdMap::default(), fable, fixed: Vec::new(), left: IdMap::default(), spread: Vec::new() };
    // the core alone still names an account at its last percent
    let alone = view.by_hand(&rooms, 428, 11, Class::Plain, None).map(|(t, _)| t);
    assert!(matches!(alone, Some(1 | 6)), "{alone:?}");

    let first = herd_pass(&mut view, &rooms);
    assert_eq!(first.iter().map(|m| m.0).collect::<Vec<_>>(), vec![432], "only the slowest pane lasts on P1 or P6: {first:?}");
    assert_every_target_lasts(&view, &rooms, &[1, 6]);
    assert_eq!(view.must_move(&rooms, 428, 11, Class::Plain).0, Move::Hold(NOWHERE), "the hold a pane with nowhere to go already gets");

    // P12's window renews: a full one runs from now
    view.accounts[11].open = true;
    view.accounts[11].five = Some(FiveHour { left: 0.29, renews_h: FIVE_H, full: 0.29 });
    let second = herd_pass(&mut view, &rooms);
    // 0.284 of a window over five hours carries 0.0568 weeks an hour: 483 would make it 0.0569
    let to_p12: Vec<(u64, u8)> = [428, 437, 479, 481, 482].into_iter().map(|sid| (sid, 12)).collect();
    assert_eq!(second, to_p12, "P12 takes what its window carries, the rest wait");
    let on_p12: f64 = view.panes.iter().filter(|p| p.1 == 12).map(|p| p.3).sum();
    assert!(on_p12 <= 0.29 / FIVE_H, "{on_p12} weeks an hour on P12");
    assert_every_target_lasts(&view, &rooms, &[1, 6, 12]);
    // no pane is sent a second time
    let mut sids: Vec<u64> = first.iter().chain(&second).map(|m| m.0).collect();
    sids.sort_unstable();
    sids.dedup();
    assert_eq!(sids.len(), first.len() + second.len());
}

/// Five refused helpers on P11 with only P1 open, at its last percent
/// and renewing in five hours.  The core alone names P1 for each; P1
/// carries none of them for `HELPER_LAST_H`, and no account the core
/// cannot weigh is left, so each holds.
#[test]
fn allocation_view_refused_helpers_are_not_sent_to_an_account_at_its_last_percent() {
    let feed: Vec<CcAccount> = [1u8, 11].into_iter().map(|n| row(n, if n == 1 { "allowed" } else { "rejected" }, 0.5, NOW + 50 * 3600, 0.5)).collect();
    let (_, rooms) = scene(feed, Vec::new());
    let q = |id: u8, r: f64, t: f64, open: bool| Quant { id, r, f: r, t, tf: t, open, stale: false, window_unread: false, five: None };
    let helpers = [701u64, 702, 703, 704, 705];
    let panes: Vec<PaneRow> = helpers.iter().map(|sid| (*sid, 11, Class::Plain, 0.006, true)).collect();
    let view = View { accounts: vec![q(1, 0.01, 5.2, true), q(11, 0.4, 150.0, false)], b_f: 0.0, b_n: 0.03, panes, rest: IdMap::default(), rule: Rule::waste(0), tokens: IdMap::default(), fable: IdMap::default(), fixed: Vec::new(), left: IdMap::default(), spread: Vec::new() };
    let alone = place_by(&view.helper_scene(&rooms, Some(701)), view.mover(701, Class::Plain), Some(11), &[], view.rule);
    assert!(matches!(alone, Placement::To(1, _)), "the core alone names P1: {alone:?}");
    let mut placed = Placed::default();
    let mut moves = Vec::new();
    for sid in helpers {
        let (m, _) = view.helper_must_move(&rooms, sid, 11, Class::Plain, &placed);
        if let Move::To(to) = m {
            placed.note(to, Class::Plain, NOW);
        }
        moves.push(m);
    }
    assert_eq!(moves, vec![Move::Hold(ALL_OUT); 5]);
}

/// The routing table, live, names P12 for a pane leaving P1; P12's
/// five-hour window has a thousandth of a week left and renews in four
/// hours, so the pane would be refused there within minutes.  The
/// table's pick is dropped and the click goes where today's choice
/// sends the pane, P3.
#[test]
fn allocation_view_a_live_route_to_an_account_that_cannot_carry_the_pane_is_dropped() {
    use crate::plugins::claudecode::allocation_route::{Pick, rebuild, set_live, shadow_pane};
    use marspot_agent::sched::level2::{Account, FLEET_PER_DAY, Input, Limits, NOTICES_PER_HOUR, plan};
    let feed: Vec<CcAccount> = [1u8, 3, 12].into_iter().map(|n| row(n, "allowed", 0.5, NOW + 50 * 3600, 0.5)).collect();
    let (_, rooms) = scene(feed, Vec::new());
    let q = |id: u8, r: f64, t: f64, five: Option<FiveHour>| Quant { id, r, f: 0.0, t, tf: t, open: true, stale: false, window_unread: false, five };
    let five = Some(FiveHour { left: 0.001, renews_h: 4.0, full: 0.29 });
    let view = View {
        accounts: vec![q(1, 0.0, 50.0, None), q(3, 0.6, 120.0, None), q(12, 0.3, 10.0, five)],
        b_f: 0.0,
        b_n: 0.01,
        panes: vec![(40, 1, Class::Plain, 0.01, false)],
        rest: IdMap::default(),
        rule: Rule::waste(0),
        tokens: IdMap::default(),
        fable: IdMap::default(),
        fixed: Vec::new(),
        left: IdMap::default(),
        spread: Vec::new(),
    };
    let today = view.by_hand(&rooms, 40, 1, Class::Plain, None).map(|p| p.0);
    assert_eq!(today, Some(3), "today's choice passes over P12");
    // the table reads P12 without its five-hour window, renewing first
    let a = [Account { q: q(12, 0.3, 10.0, None), spare: 0.3, price: [1.0, 1.0], renewed: false }, Account { q: q(3, 0.6, 120.0, None), spare: 0.6, price: [1.0, 1.0], renewed: false }];
    let input = Input { accounts: &a, panes: &[], young: [0.0; 2], window_full: KAPPA_FABLE, pi: 0.5, fleet_left: FLEET_PER_DAY, notices_left: NOTICES_PER_HOUR, stale_feed: false, limits: Limits::STEADY };
    let now = super::super::rooms::unix_now();
    rebuild(&input, &plan(&input, None), None, None, None, now);
    set_live(true);
    let (_, pick) = shadow_pane("badge", 40, Class::Plain, 0.01, Some(1), Some(3), now);
    assert!(matches!(pick, Pick::To { to: 12, .. }), "the live table names P12: {pick:?}");
    assert_eq!(view.routed(&rooms, "badge", 40, 1, Class::Plain, None, today), None);
    assert_eq!(view.by_hand(&rooms, 40, 1, Class::Plain, None).map(|p| p.0), Some(3));
    set_live(false);
}

/// A refused Fable helper on P1; P2, the only other account allowed,
/// has its week read at 20% and its Fable cap unread.  The core weighs
/// P2 with no Fable left and carries nothing there, but the fallback
/// sends a helper to an account with no reading for its model, as it
/// sends a Fable pane, so the helper goes to P2.
#[test]
fn allocation_view_a_refused_fable_helper_goes_where_its_cap_is_unread() {
    let mut feed = vec![row(1, "rejected", 0.5, NOW + 50 * 3600, 1.0), row(2, "allowed", 0.2, NOW + 50 * 3600, 0.0)];
    feed[1].model_limits[0].util = None;
    let (_, rooms) = scene(feed, Vec::new());
    assert!(!rooms[1].1.known_for(Some(FABLE)) && rooms[1].1.known_for(None), "{:?}", rooms[1].1);
    let q = |id: u8, r: f64, f: f64, open: bool| Quant { id, r, f, t: 50.0, tf: 50.0, open, stale: false, window_unread: false, five: None };
    let view = View {
        accounts: vec![q(1, 0.5, 0.0, false), q(2, 0.8, 0.0, true)],
        b_f: 0.006,
        b_n: 0.0,
        panes: vec![(801, 1, Class::Restricted, 0.006, true)],
        rest: IdMap::default(),
        rule: Rule::waste(0),
        tokens: IdMap::default(),
        fable: IdMap::default(),
        fixed: Vec::new(),
        left: IdMap::default(),
        spread: Vec::new(),
    };
    let (m, _) = view.helper_must_move(&rooms, 801, 1, Class::Restricted, &Placed::default());
    assert_eq!(m, Move::To(2));
}
