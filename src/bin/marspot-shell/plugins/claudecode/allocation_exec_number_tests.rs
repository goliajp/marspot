//! A pane on the second number of a shared login: the planner names its
//! account by the first number, while every word the session hears and
//! every switch line names the number the pane is on.

use super::say::{SAID, carry_on_body, notice_body};
use super::*;

/// Pane 441 on P9, a second number of the account the planner names P3.
fn on_nine(now: i64) -> Snapshot {
    let mut s = snap(now, &[(441, 3, true)]);
    s.panes[0].number = 9;
    s
}

fn said() -> Vec<(u64, u8, String)> {
    SAID.with(|s| s.borrow().clone())
}

fn logged(log: &[(&'static str, String)], tag: &str) -> Vec<String> {
    log.iter().filter(|(t, _)| *t == tag).map(|(_, l)| l.clone()).collect()
}

/// An executor at C that told 441 on P9 at `NOW` that it moves to P7.
fn told_on_nine(name: &str) -> (PathBuf, Allocation, Exec, Vec<(&'static str, String)>) {
    let r = root(name);
    let mut a = Allocation::new(events_dir(&r));
    let mut x = exec_at(&r, at(Step::C), Step::E);
    let mut log = Vec::new();
    SAID.with(|s| s.borrow_mut().clear());
    assert!(scan(&mut x, &mut a, &on_nine(NOW), &quiet(false), &[watch()], &mut log).is_empty());
    assert_eq!(said(), [(441, 9, notice_body(9, 7))], "the notice names the number the pane is on");
    (r, a, x, log)
}

#[test]
fn allocation_exec_a_pane_on_a_second_number_is_told_and_ordered_by_the_number_it_is_on() {
    let (r, mut a, mut x, mut log) = told_on_nine("number-order");
    let o = scan(&mut x, &mut a, &on_nine(NOW + NOTICE_S), &quiet(false), &[watch()], &mut log);
    assert_eq!(o, vec![order(NOW)], "the order names the account as the planner does");
    let line = logged(&log, "sched.switch.order");
    assert!(line.len() == 1 && line[0].starts_with(&format!("sid=441 P9 → P7 account=P3 noticed_s={NOTICE_S} ")), "{line:?}");
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_pane_on_a_second_number_called_off_by_a_person_hears_to_carry_on_at_its_number() {
    let (r, mut a, mut x, mut log) = told_on_nine("number-attended");
    scan(&mut x, &mut a, &on_nine(NOW + 30), &quiet(true), &[watch()], &mut log);
    assert!(events(&a, "switch").iter().any(|e| e.detail.contains("cancelled why=attended told=1")), "{:?}", events(&a, "switch"));
    assert_eq!(said().last(), Some(&(441, 9, carry_on_body())), "{:?}", said());
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn allocation_exec_a_pane_on_a_second_number_whose_switch_the_plan_dropped_hears_to_carry_on_at_its_number() {
    let (r, mut a, mut x, mut log) = told_on_nine("number-dropped");
    scan(&mut x, &mut a, &on_nine(NOW + 10), &quiet(false), &[], &mut log);
    assert_eq!(said().last(), Some(&(441, 9, carry_on_body())), "{:?}", said());
    assert_eq!(logged(&log, "sched.switch.cancelled"), ["sid=441 P9 → P7 account=P3 why=no_longer_planned told=1"]);
    let _ = fs::remove_dir_all(&r);
}
