//! A kept pane with no account of its own that finds none to pick.

use marspot_term::kept_panes;
use marspot_term::kept_panes::Kept;

use super::tests::{kimi_row, logged, obs, plugin, session_dir, settled, world};
use super::*;
use crate::plugins::handoff::Agent;
use crate::plugins::usage::login_read::signed_in::fixture::{log_in, log_out};

/// A kept pane with no account of its own that finds none to pick (here
/// nobody is logged in to any) is asked again on the same growing wait
/// as one whose own account is refused, and started once a login is
/// written, by the same keeper.
#[test]
fn a_kept_pane_with_no_account_of_its_own_asks_again_until_one_can_be_picked() {
    let w = world("kept-no-pick");
    let three = w.dir.join("home/.kimi-code-profile-3");
    log_out(Agent::Kimi, &three);
    session_dir(83);
    kept_panes::keep(Kept { profile: None, ..kimi_row(Some(83)) }).unwrap();
    let mut p = plugin(&w.host);
    p.opened_here.insert(83);
    settled(&mut p, &w.host, &obs(&[83]));
    assert!(w.host.sent.lock().unwrap().is_empty());
    assert_eq!(p.unusable[&83].gap, ACCOUNT_AGAIN, "waits to ask again");
    assert!(!p.started.contains(&83));
    p.unusable.get_mut(&83).unwrap().next = Instant::now();
    settled(&mut p, &w.host, &obs(&[83]));
    assert_eq!(p.unusable[&83].gap, ACCOUNT_AGAIN * 2, "asked again, twice the wait");
    assert_eq!(logged(&w.host, "account_not_usable"), 1, "said once while it waits");
    assert_eq!(logged(&w.host, "no_line"), 0);
    log_in(Agent::Kimi, &three, "three");
    p.unusable.get_mut(&83).unwrap().next = Instant::now();
    settled(&mut p, &w.host, &obs(&[83]));
    assert_eq!(w.host.sent.lock().unwrap().len(), 1, "started once an account can be picked");
    assert!(p.unusable.is_empty());
}
