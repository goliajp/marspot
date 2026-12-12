//! The fixture's facts replayed under each profile, against what
//! today's rule did over the same hours: Fable lapsed, `Phi` other
//! models took, switches, refusals.

use std::collections::HashMap;

use super::super::Limits;
use super::fx::{Fx, fixture, refused_today};
use super::propose::{most_in_a_day, proposals};
use super::{Mode, Out, run};

const JST: i64 = 9 * 3600;

pub(super) struct Sum {
    /// Fable lapsed (`fable_lapse`) at renewals.
    lapsed: f64,
    /// The window beyond the week at renewals: other models took the
    /// week it needed.
    stranded: f64,
    /// The stranded window lost for want of what other models took
    /// beyond level 1's spare, the reserve it judged Fable would use, up
    /// to the Fable work the account left unserved in the cycle: what
    /// holding the reserve back would have saved.
    lost_reserve: f64,
    phi: f64,
    /// `Phi` other models took while another open account had other-model room.
    phi_room: f64,
    /// Demand no account served.
    unmet: f64,
    planned: usize,
    /// Planned switches the fleet's daily limit counts (not averting a refusal soon).
    counted: usize,
    moves: usize,
    pub refusals: usize,
    /// Planned switches and refusals before the first recorded boundary.
    early: (usize, usize),
    /// From the first recorded boundary on, a day: planned switches,
    /// those the fleet's limit counts, and every change of account.
    pub late_per_day: (f64, f64, f64),
    /// Most switches the planner proposed in any 24 hours, before the
    /// executor's daily limit held any back: not exempt, exempt; and the
    /// most it made in any 24 hours.
    pub proposed_day: (usize, usize),
    pub planned_day: usize,
    /// Switches proposed, not exempt and exempt, and of them those the
    /// daily limit held back and that were never made.
    proposed: (usize, usize),
    pub held: (usize, usize),
    /// Most planned switches of one pane in one JST day, and of every change.
    pane_day: usize,
    pane_day_all: usize,
    /// Changes of account of one pane less than an hour apart, planned
    /// switches and refusals alike.
    pub within_hour: usize,
    notices: usize,
    pub full: usize,
}

fn per_pane_day(v: impl Iterator<Item = (i64, u64)>) -> usize {
    let mut m: HashMap<(u64, i64), usize> = HashMap::new();
    for (at, sid) in v {
        *m.entry((sid, (at + JST).div_euclid(86_400))).or_default() += 1;
    }
    m.values().copied().max().unwrap_or(0)
}

pub(super) fn sum(fx: &Fx, o: &Out) -> Sum {
    let props = proposals(&o.looks);
    let mut within_hour = 0;
    for (k, a) in o.moves.iter().enumerate() {
        within_hour += o.moves[k + 1..].iter().filter(|b| b.1 == a.1 && (b.0 - a.0).abs() < 3600).count();
    }
    Sum {
        lapsed: 100.0 * o.fable_lapsed,
        stranded: 100.0 * o.fable_stranded,
        lost_reserve: 100.0 * o.cycles.iter().map(|c| c.for_want_of_reserve()).sum::<f64>(),
        phi: 100.0 * o.phi_taken,
        phi_room: 100.0 * o.phi_taken_room,
        unmet: 100.0 * o.unmet,
        planned: o.planned.len(),
        counted: o.planned.iter().filter(|x| !x.5).count(),
        moves: o.moves.len(),
        refusals: o.refusals.len(),
        early: (o.planned.iter().filter(|x| x.0 < fx.bounds_from).count(), o.refusals.iter().filter(|x| x.0 < fx.bounds_from).count()),
        late_per_day: {
            let d = (fx.t0 + fx.len - fx.bounds_from) as f64 / 86_400.0;
            let late = |at: i64| at >= fx.bounds_from;
            let n = |c: usize| c as f64 / d;
            (n(o.planned.iter().filter(|x| late(x.0)).count()), n(o.planned.iter().filter(|x| late(x.0) && !x.5).count()), n(o.moves.iter().filter(|x| late(x.0)).count()))
        },
        proposed_day: (most_in_a_day(props.iter().filter(|p| !p.exempt).map(|p| p.at)), most_in_a_day(props.iter().filter(|p| p.exempt).map(|p| p.at))),
        planned_day: most_in_a_day(o.planned.iter().map(|x| x.0)),
        proposed: (props.iter().filter(|p| !p.exempt).count(), props.iter().filter(|p| p.exempt).count()),
        held: (props.iter().filter(|p| p.held && !p.exempt).count(), props.iter().filter(|p| p.held && p.exempt).count()),
        pane_day: per_pane_day(o.planned.iter().map(|x| (x.0, x.1))),
        pane_day_all: per_pane_day(o.moves.iter().copied()),
        within_hour,
        notices: o.notices,
        full: o.full,
    }
}

impl Sum {
    /// Every Fable point lost: lapsed or stranded.
    pub(super) fn lost(&self) -> f64 {
        self.lapsed + self.stranded
    }
}

fn days(fx: &Fx) -> f64 {
    fx.len as f64 / 86_400.0
}

fn report(fx: &Fx, name: &str, s: &Sum) {
    let d = days(fx);
    println!(
        "{name}: fable lapsed {:.1} pts, stranded by the week cap {:.1} pts ({:.1} of it for want of the reserve other models took), phi taken {:.1} pts ({:.1} while another account had other-model room), unmet {:.1} pts, planned {} ({:.1}/day, counted {:.1}/day), all switches {} ({:.1}/day), refusals {}, before boundaries planned {} refusals {}, from boundaries a day planned {:.1} counted {:.1} all {:.1}, most proposed in any 24 hours {} (exempt {}, most made {}), proposed {} (exempt {}), held back by the daily limit {:.1}/day (exempt {:.1}/day), most planned per pane per day {} (all changes {}), changes of one pane within an hour {}, notices {}, full searches {}",
        s.lapsed,
        s.stranded,
        s.lost_reserve,
        s.phi,
        s.phi_room,
        s.unmet,
        s.planned,
        s.planned as f64 / d,
        s.counted as f64 / d,
        s.moves,
        s.moves as f64 / d,
        s.refusals,
        s.early.0,
        s.early.1,
        s.late_per_day.0,
        s.late_per_day.1,
        s.late_per_day.2,
        s.proposed_day.0,
        s.proposed_day.1,
        s.planned_day,
        s.proposed.0,
        s.proposed.1,
        s.held.0 as f64 / d,
        s.held.1 as f64 / d,
        s.pane_day,
        s.pane_day_all,
        s.within_hour,
        s.notices,
        s.full
    );
}

fn detail(o: &Out) {
    let cycles: Vec<String> = o
        .cycles
        .iter()
        .map(|c| format!("+{:.1}h P{} week {:.1} fable {:.1} lapsed {:.1} stranded {:.1} taken {:.1} (reserve {:.1}) fable unserved {:.1}", (c.at - fixture().t0) as f64 / 3600.0, c.id, 100.0 * c.week, 100.0 * c.fable, 100.0 * c.lapsed, 100.0 * c.stranded, 100.0 * c.taken, 100.0 * c.taken_reserve, 100.0 * c.unmet_f))
        .collect();
    println!("  cycles: {}", cycles.join("; "));
    println!("  reserve taken {:.1} pts (a mixed pane's where nothing held both classes {:.1}); phi taken while another account had other-model room {:.1} pts; other-model use held by strict waits {:.1} pts", 100.0 * o.reserve_taken, 100.0 * o.unavoidable, 100.0 * o.phi_taken_room, 100.0 * o.waited);
    let mut by: Vec<(&(u8, u64), &f64)> = o.taken_by.iter().filter(|x| *x.1 >= 0.005).collect();
    by.sort_by(|a, b| b.1.total_cmp(a.1));
    let by: Vec<String> = by.iter().map(|((id, sid), x)| format!("{sid} on P{id} {:.1}", 100.0 * **x)).collect();
    println!("  reserve taken by pane: {}", by.join(", "));
    println!("  the executor on open windows answered wait {} notify {} switch {}", o.diag[0], o.diag[1], o.diag[2]);
    let mut churn: Vec<(&u64, &[usize; 7])> = o.churn.iter().filter(|x| x.1[1] + x.1[2] + x.1[4] > 0).collect();
    churn.sort_by_key(|x| std::cmp::Reverse(x.1[1] + x.1[2]));
    let churn: Vec<String> = churn.iter().take(8).map(|(sid, c)| format!("{sid} watched {} retargeted {} dropped {} later {} notice orphaned {} ended for gain {} otherwise {}", c[0], c[1], c[2], c[3], c[4], c[5], c[6])).collect();
    println!("  watched switches by pane: {}", churn.join("; "));
}

/// Today's rule on the same world: panes where they really were.
fn today(fx: &Fx) -> Sum {
    sum(fx, &run(fx, Mode::Actual))
}

#[test]
fn sched_replay_the_fixture_reads_as_recorded_and_today_matches_it() {
    let fx = fixture();
    assert_eq!(refused_today(&fx), 32, "today's rule moved 32 refused panes in the window");
    assert_eq!(fx.start.len(), 8);
    assert!(fx.bounds_from > fx.t0 && fx.bounds_from < fx.t0 + fx.len);
    let used: f64 = fx.usage.values().flatten().map(|u| u.2).sum();
    assert!((4.9..5.2).contains(&used), "{used} weeks used in the window");
    let o = run(&fx, Mode::Actual);
    let s = sum(&fx, &o);
    report(&fx, "today", &s);
    detail(&o);
}

/// The routing table's priced pick placing new and refused panes, each
/// profile against today's rule: reported, held to no bar yet.
#[test]
#[ignore = "a report: three replays of the records"]
fn sched_replay_priced_placement_report() {
    let fx = fixture();
    report(&fx, "today", &today(&fx));
    for lim in [Limits::STEADY, Limits::BALANCED, Limits::FULL] {
        let o = super::run_priced(&fx, Mode::Planner(lim));
        report(&fx, &format!("{} priced", lim.profile.word()), &sum(&fx, &o));
        detail(&o);
    }
}

/// An account that is logged in during the recorded day serves from
/// then on, and one that goes serves nothing more: the pane on it is
/// refused there, and under the planner moved to the account that came.
#[test]
fn sched_replay_takes_an_account_that_comes_or_goes_in_the_day() {
    use super::fx::Ev;
    use crate::quota::Class;
    const H: i64 = 3600;
    let week = super::WEEK;
    let mut fx = Fx { t0: 0, len: 4 * H, step: 300, start: vec![(9, 1.0, 0.25, week, week)], bounds_from: i64::MAX, ..Fx::default() };
    fx.events = vec![(0, Ev::Bind(7, 9, Class::Plain)), (H, Ev::Join(10, 1.0, 0.25, week, week)), (H, Ev::Bind(7, 10, Class::Plain)), (2 * H, Ev::Leave(10))];
    for k in 0..fx.len / fx.step {
        fx.usage.insert(k, vec![(7, Class::Plain, 0.001, 0)]);
    }
    let actual = run(&fx, Mode::Actual);
    assert_eq!(actual.refusals.first().map(|r| (r.0 >= 2 * H, r.1)), Some((true, 10)), "{:?}", actual.refusals);
    assert!(actual.refusals.iter().all(|r| r.0 >= 2 * H && r.1 == 10), "P10 served while it was there");
    assert!(actual.unmet > 0.0);
    // under the planner the pane stays where it is placed: P9 goes instead
    fx.events[3] = (2 * H, Ev::Leave(9));
    let planned = run(&fx, Mode::Planner(Limits::STEADY));
    assert!(planned.moves.iter().any(|m| m.0 >= H && m.1 == 7), "moved onto the account that came");
    assert!(planned.unmet <= 0.001 + crate::quota::EPS, "at most one step unserved: {}", planned.unmet);
    assert!(planned.planned.iter().all(|p| p.0 < 2 * H || p.3 != 9), "nothing planned onto P9 once it went");
}

/// Accounts change while the planner runs, as the shell sees them: nine,
/// a tenth logged in, P5 from the middle removed, then three more for
/// twelve.  Read at a cut after each change, the accounts the plan holds
/// are exactly those and the quota it sees is theirs, P5's counting
/// nowhere once it went; with use on every pane, nothing is planned onto
/// P5 after it went or onto an account before it came, and the pane left
/// on P5 moves to an account that is there.
#[test]
fn sched_replay_follows_nine_accounts_to_ten_one_fewer_and_twelve() {
    use super::fx::Ev;
    use crate::quota::Class;
    const H: i64 = 3600;
    let week = super::WEEK;
    let left = |id: u8| 0.3 + f64::from(id) / 100.0;
    let acc = |id: u8| (id, left(id), 0.25, week, week);
    let mut fx = Fx { t0: 0, len: 5 * H, step: 300, start: (1..=9).map(acc).collect(), bounds_from: i64::MAX, ..Fx::default() };
    fx.events = (1..=9u8).map(|id| (0, Ev::Bind(u64::from(id), id, Class::Plain))).collect();
    let join = |at: i64, id: u8| (at, Ev::Join(id, left(id), 0.25, week, week));
    fx.events.push(join(H + 60, 10));
    fx.events.push((2 * H + 60, Ev::Leave(5)));
    fx.events.extend([11, 12, 13].map(|id| join(3 * H + 60, id)));
    let steps: Vec<(i64, &[u8])> = vec![
        (4, &[1, 2, 3, 4, 5, 6, 7, 8, 9]),
        (3, &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]),
        (2, &[1, 2, 3, 4, 6, 7, 8, 9, 10]),
        (1, &[1, 2, 3, 4, 6, 7, 8, 9, 10, 11, 12, 13]),
    ];
    let backs: Vec<i64> = steps.iter().map(|s| s.0).collect();
    let cuts = super::run_cuts(&fx, Mode::Planner(Limits::STEADY), false, None, &backs);
    for ((back, want), o) in steps.iter().zip(&cuts) {
        let ids: Vec<u8> = o.ends.iter().map(|e| e.id).collect();
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        assert_eq!(sorted, *want, "{back} h before the end");
        let seen: f64 = o.ends.iter().map(|e| e.week).sum();
        let theirs: f64 = want.iter().map(|id| left(*id)).sum();
        assert!((seen - theirs).abs() < 1e-9, "{back} h before the end: the plan sees {seen}, the accounts hold {theirs}");
    }
    assert_eq!(cuts[3].ends.len(), 12);

    for k in 0..fx.len / fx.step {
        fx.usage.insert(k, (1..=9u64).map(|sid| (sid, Class::Plain, 0.0004, 0)).collect());
    }
    let o = run(&fx, Mode::Planner(Limits::STEADY));
    let came = |to: u8| match to {
        10 => H + 60,
        11..=13 => 3 * H + 60,
        _ => 0,
    };
    assert!(o.planned.iter().all(|p| p.0 < 2 * H + 60 || p.3 != 5), "planned onto P5 after it went: {:?}", o.planned);
    assert!(o.planned.iter().all(|p| p.0 >= came(p.3)), "planned onto an account before it came: {:?}", o.planned);
    // the step that reads P5's going is the one starting at two hours
    assert!(o.refusals.iter().all(|r| r.1 != 5 || r.0 >= 2 * H), "P5 served while it was there: {:?}", o.refusals);
    assert!(o.moves.iter().any(|m| m.1 == 5 && m.0 >= 2 * H), "the pane on P5 moved on: {:?}", o.moves);
    assert!(o.ends.iter().all(|e| e.id != 5));
}

/// A pane opened while the replay's accounts differ from the recorded
/// ones: the account the records opened it on has nothing left here, and
/// more panes open than the table holds.  Each goes to an open account
/// and stays; none is opened on the spent account to be refused there.
#[test]
fn sched_replay_opens_a_new_pane_on_an_open_account_when_the_recorded_one_is_spent() {
    use super::fx::Ev;
    use crate::quota::Class;
    const H: i64 = 3600;
    let week = super::WEEK;
    let mut fx = Fx { t0: 0, len: 4 * H, step: 300, start: vec![(1, 1.0, 0.25, week, week), (6, 0.9, 0.25, week, week), (7, 0.0, 0.0, week, week)], bounds_from: i64::MAX, ..Fx::default() };
    fx.events = vec![(0, Ev::Bind(1, 1, Class::Plain)), (0, Ev::Bind(2, 6, Class::Plain))];
    let new: Vec<u64> = (10..20).collect();
    fx.events.extend(new.iter().map(|sid| (2 * H + 10, Ev::New(*sid, 7, Class::Plain))));
    for k in 0..fx.len / fx.step {
        let mut v = vec![(1, Class::Plain, 0.0005, 0), (2, Class::Plain, 0.0005, 0)];
        if k * fx.step >= 2 * H + 300 {
            v.extend(new.iter().map(|sid| (*sid, Class::Plain, 0.0002, 0)));
        }
        fx.usage.insert(k, v);
    }
    let o = run(&fx, Mode::Planner(Limits::FULL));
    assert!(o.refusals.is_empty(), "refused: {:?}", o.refusals);
    assert!(o.moves.iter().all(|m| m.0 - (2 * H + 10) >= H || !new.contains(&m.1)), "a new pane moved within its first hour: {:?}", o.moves);
    assert!(o.unmet <= crate::quota::EPS, "unserved: {}", o.unmet);
}

/// The shell restarting under its panes: every pane goes and comes back
/// at once, each process still on its account.  A pane the replay had
/// comes back on the account it was on here, not the one the records
/// reopen it on; a new pane stays on its recorded account while that is
/// open.  Here the records reopen pane 1 on P6 while the replay has it
/// on P1, and P6 goes an hour later: only the new pane is refused there.
#[test]
fn sched_replay_a_pane_the_shell_restarts_under_comes_back_where_the_replay_had_it() {
    use super::fx::Ev;
    use crate::quota::Class;
    const H: i64 = 3600;
    let week = super::WEEK;
    let mut fx = Fx { t0: 0, len: 4 * H, step: 300, start: vec![(1, 0.5, 0.25, week, week), (6, 1.0, 0.25, week, week)], bounds_from: i64::MAX, ..Fx::default() };
    fx.events = vec![
        (0, Ev::Bind(1, 1, Class::Plain)),
        (H, Ev::Bind(1, 6, Class::Plain)),
        (2 * H, Ev::Gone(1)),
        (2 * H, Ev::New(1, 6, Class::Plain)),
        (2 * H, Ev::New(2, 6, Class::Plain)),
        (3 * H, Ev::Leave(6)),
    ];
    for k in 0..fx.len / fx.step {
        let mut v = vec![(1, Class::Plain, 0.0005, 0)];
        if k * fx.step >= 2 * H + 300 {
            v.push((2, Class::Plain, 0.0005, 0));
        }
        fx.usage.insert(k, v);
    }
    let o = run(&fx, Mode::Planner(Limits::STEADY));
    assert!(o.moves.iter().all(|m| m.0 >= 3 * H), "a pane moved before P6 went: {:?}", o.moves);
    assert!(o.refusals.iter().all(|r| r.2 == 2), "pane 1 came back on P6: {:?}", o.refusals);
    assert_eq!(o.refusals.first().map(|r| (r.1, r.2)), Some((6, 2)), "the new pane stays on P6 until it goes: {:?}", o.refusals);
}
