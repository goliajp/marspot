//! A resting move that fills a stock a five-hour window rations is made
//! with the day's switches used up.

use super::*;
use crate::plugins::allocation::{FIVE_FULL, FiveHour};
use marspot_agent::sched::drive::day::DayLeft;

/// The resting pane on P2 that the objective sends to P1, switching live
/// and no switch left to the day; with `rationed`, P1 as the move read it
/// is P11's shape: its week lapsing in 13.6 h behind a five-hour window;
/// with `landing`, the busy pane beside it, moved to P1 a moment ago, is
/// not bound there yet.
fn moved_on_a_full_day(rationed: bool, landing: bool) -> usize {
    let home = quota_home("plan");
    feed(&home);
    let host = FakeHost::new(home.join("state"));
    let sid = 81u64;
    let mut on_p2 = pane_on_p1(&home, "u-81");
    on_p2.profile_num = 2;
    on_p2.config_dir = Some(home.join(".claude-profile-2").to_string_lossy().into_owned());
    let mut plugin = stranded_plugin(on_p2.clone(), sid);
    let mut beside = on_p2;
    beside.uuid = "u-80".into();
    plugin.last_meta.insert(BESIDE, beside);
    plugin.host_load = || None;
    if landing {
        plugin.rebalanced.insert(BESIDE, (std::time::Instant::now(), 1));
    }
    host.status.lock().unwrap().insert(
        sid,
        crate::plugins::PaneStatusView { status: marspot_agent::state::PaneStatus::AwaitingUser, held: Duration::from_secs(600), quiescent: true },
    );
    let mut alloc = Allocation::new(events_dir(&marspot::paths::state_root()));
    let mut result = scan(&plugin, sid, &mut alloc);
    let (to, _, inputs) = result.alloc.as_mut().unwrap().rest.get_mut(&sid).expect("the resting move is due");
    assert_eq!(*to, 1);
    if rationed {
        let p1 = inputs.accounts.iter_mut().find(|q| q.id == 1).unwrap();
        (p1.t, p1.tf) = (13.6, 13.6);
        p1.five = Some(FiveHour { left: FIVE_FULL, renews_h: 4.9, full: FIVE_FULL });
    }
    result.day_left = DayLeft::NONE;
    marspot::settings::set_for_test(marspot::settings::Settings { cc_rebalance: marspot::settings::Rebalance::Live, ..Default::default() });
    plugin.sweep_unusable_profiles(&host, &result);
    host.submitted.lock().unwrap().len()
}

#[test]
fn rebalance_a_move_that_fills_a_rationed_stock_is_made_on_a_full_day() {
    assert_eq!(moved_on_a_full_day(true, false), 1, "P1 rationed and lapsing: the move fills it");
    assert_eq!(moved_on_a_full_day(false, false), 0, "P1 with hours to spare: the day's cap holds the move");
    assert_eq!(moved_on_a_full_day(true, true), 0, "a pane still on its way to P1: the next waits for the loads to show it");
}
