use super::*;

#[test]
fn sched_drive_refusals_count_each_once_and_judge_it_by_the_plan_before_it() {
    let mut r = Refusals::default();
    r.foreseen = vec![2];
    assert!(r.note(100, [(1, 90), (2, 95)].into_iter(), &[1, 2]));
    assert!(!r.note(110, [(1, 90), (2, 95)].into_iter(), &[1, 2]), "the same refusals again");
    assert_eq!(r.take_new(), vec![1, 2]);
    assert!(r.take_new().is_empty());
    assert_eq!(r.unforeseen(110), 1);
    // the executor reached the foreseen one after its refusal: late
    r.handed([1, 2].iter(), 120);
    assert_eq!(r.of_day(120), (1, 1, 1));
    // a day later all of it is forgotten
    assert_eq!(r.of_day(120 + 86_400), (0, 0, 0));
    assert_eq!(r.unforeseen(100 + 86_400), 0);
    // a pane gone is forgotten: its next refusal counts again
    assert!(!r.note(200, std::iter::empty(), &[2]));
    assert!(r.note(210, [(1, 90)].into_iter(), &[1, 2]));
}

#[test]
fn sched_drive_hourly_planner_plans_first_on_the_hour_and_after_a_refusal() {
    let mut p = Planner::default();
    p.cadence = Cadence::Hourly;
    assert!(p.wants(1800, false), "the first pass");
    p.planned_once = true;
    assert!(!p.wants(1800, false));
    assert!(p.wants(1800, true));
    assert!(p.wants(3600, false));
    p.at = 1800;
    assert_eq!(p.due(), Some(3600));
    let t = Planner::default();
    assert!(t.wants(1800, false), "as the shell drives it, every pass");
    assert_eq!(t.due(), None, "no committed switch to wake for");
}

#[test]
fn sched_drive_a_standing_structure_that_stops_holding_is_searched_in_the_same_pass() {
    use crate::sched::level2::tests::{acct, input, pane};
    use crate::sched::level2::{Account, Pane};
    use crate::sched::level2::trigger::Why;
    let a = [acct(1, 0.02, 0.0, 100.0), acct(2, 0.6, 0.0, 120.0)];
    let mut p = [pane(10, 1, false, 0.0, 0.006), pane(11, 1, false, 0.0, 0.002), pane(12, 1, false, 0.0, 0.004)];
    let now = 1_800_000_000;
    fn at(planner: &mut Planner, a: &[Account], p: &[Pane], now: i64) -> Ran {
        planner.pass(&Obs { now, input: &input(a, p), refused: false, offers: 0, outside: &[], digest: Some(1), today: None })
    }
    let mut planner = Planner::default();
    let first = at(&mut planner, &a, &p, now);
    assert_eq!(first.due, Some(Why::First));
    let s = planner.standing.switches.first().copied().expect("the plan moves a pane");
    assert!(s.order == 0 && s.open_at > now + 10, "{s:?}");
    // the pane left its account on its own inside the minute: no trigger
    // is due, and the standing structure no longer holds
    let k = p.iter().position(|x| x.sid == s.sid).expect("the pane");
    p[k].on = 2;
    let ran = at(&mut planner, &a, &p, now + 10);
    assert_eq!(ran.due, Some(Why::Unheld));
    assert!(ran.done.is_some(), "a full search ran");
    assert!(!planner.standing.switches.iter().any(|x| x.sid == s.sid && x.from == 1), "{:?}", planner.standing.switches);
}
