use super::*;
use crate::quota::RHO0;

fn acct(id: u8, week_used: f64, fable_used: f64, t: f64, tf: f64) -> Quant {
    Quant { id, r: 1.0 - week_used, f: crate::quota::KAPPA_FABLE * (1.0 - fable_used), t, tf, open: true, stale: false, window_unread: false, five: None }
}

fn mover(class: Class) -> Mover {
    Mover { class, rate: RHO0, tokens: None, fable: None }
}

/// `n` Fable panes and `plain` plain ones on one account.
fn load(n: usize, plain: usize) -> Load {
    Load { restricted: RHO0 * n as f64, plain: RHO0 * plain as f64 }
}

#[test]
fn sched_drive_spread_a_crowded_fable_window_offers_the_accounts_with_fable_room() {
    let crowded = acct(7, 0.60, 0.95, 48.0, 48.0);
    let accounts = [acct(2, 0.30, 0.0, 100.0, 100.0), acct(3, 0.0, 0.0, 100.0, 100.0), crowded.clone()];
    let loads = [Load::default(), Load::default(), load(6, 1)];
    let (need, among) = targets(&accounts, &loads, 2, mover(Class::Restricted), true).expect("it runs short of Fable");
    assert_eq!((need, among), (Need::Fable, vec![2, 3]));
    assert_eq!(targets(&accounts, &loads, 2, mover(Class::Plain), true), None, "the plain pane's room holds it to the renewal");
    // one account's Fable spent, the other refusing: nowhere to go
    let mut shut = acct(3, 0.0, 0.0, 100.0, 100.0);
    shut.open = false;
    let none = [acct(2, 0.80, 1.0, 100.0, 100.0), shut, crowded];
    assert_eq!(targets(&none, &loads, 2, mover(Class::Restricted), true), None);
}

#[test]
fn sched_drive_spread_two_accounts_alike_offer_each_other_nothing() {
    let alike = [acct(1, 0.5, 0.8, 100.0, 100.0), acct(2, 0.5, 0.8, 100.0, 100.0)];
    for loads in [[load(3, 0), load(3, 0)], [load(2, 0), load(4, 0)]] {
        for i in 0..2 {
            assert_eq!(targets(&alike, &loads, i, mover(Class::Restricted), true), None, "{loads:?} {i}");
        }
    }
}

#[test]
fn sched_drive_spread_a_window_that_renews_before_it_runs_out_offers_nothing() {
    let soon = acct(7, 0.60, 0.95, 5.0, 0.5);
    let accounts = [acct(2, 0.30, 0.0, 100.0, 100.0), soon];
    assert_eq!(targets(&accounts, &[Load::default(), load(6, 1)], 1, mover(Class::Restricted), true), None);
}

#[test]
fn sched_drive_spread_a_plain_pane_is_offered_room_only_when_fable_wants_its_own() {
    let thin = acct(1, 0.7, 0.44, 40.0, 40.0);
    let wide = acct(2, 0.2, 1.0, 100.0, 100.0);
    let accounts = [thin, wide];
    let loads = [load(0, 1), Load::default()];
    assert_eq!(targets(&accounts, &loads, 0, mover(Class::Plain), false), None);
    assert_eq!(targets(&accounts, &loads, 0, mover(Class::Plain), true), Some((Need::Plain, vec![2])));
}
