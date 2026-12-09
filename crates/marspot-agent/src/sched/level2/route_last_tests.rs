//! What a placement says of the last percent for the go-live ladder:
//! the table's order never sends a newcomer to an account at its last
//! percent while another has room, so a placement there that is flagged
//! is a regression the ladder rolls back on.

use super::super::{Newcomer, Routing};
use crate::quota::Class;
use crate::sched::level2::plan;
use crate::sched::level2::tests::{acct, input};

fn helper(class: Class) -> Newcomer {
    let rate = crate::quota::RHO0;
    Newcomer { class, rate, high: rate * 1.5, life_h: 0.25, share: None }
}

#[test]
fn sched_route_last_is_said_only_while_another_account_has_room() {
    // P8 reads 99%, P9 has half a week
    let a = [acct(8, 0.01, 0.0, 7.3), acct(9, 0.5, 0.0, 124.3)];
    let i = input(&a, &[]);
    let r = Routing::of(&i, &plan(&i, None));
    assert!(r.last_while_room(8, Class::Plain, |_| true), "P8 while P9 has room");
    assert!(!r.last_while_room(9, Class::Plain, |_| true), "P9 is not at its last percent");
    assert!(!r.last_while_room(8, Class::Plain, |id| id != 9), "P9 is no candidate: the pane leaves it");
    // the table itself never places there, so its placements say nothing
    let p = r.clone().place_or(&helper(Class::Plain), None, Some(8)).unwrap();
    assert_eq!((p.to, p.last), (9, false));
}

#[test]
fn sched_route_last_is_not_said_when_nothing_else_has_room() {
    // P2 reads 99%, P4 is spent: the last percent is all there is
    let a = [acct(2, 0.01, 0.0, 10.0), acct(4, 0.0, 0.0, 120.0)];
    let i = input(&a, &[]);
    let mut r = Routing::of(&i, &plan(&i, None));
    assert!(!r.last_while_room(2, Class::Plain, |_| true));
    let p = r.place(&helper(Class::Plain), None).unwrap();
    assert_eq!((p.to, p.last), (2, false));
    // a Fable window at its last percent, the other account's spent
    let a = [acct(5, 0.3, 0.005, 3.0), acct(7, 0.0, 0.0, 150.0)];
    let i = input(&a, &[]);
    let r = Routing::of(&i, &plan(&i, None));
    assert!(!r.last_while_room(5, Class::Restricted, |_| true));
}
