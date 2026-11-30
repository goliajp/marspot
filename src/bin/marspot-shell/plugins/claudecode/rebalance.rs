//! When a pane that is not stuck may be moved: the shared vetoes
//! (`drive::gate`) with this machine's busy load.

use marspot_agent::sched::drive::gate;
pub(super) use marspot_agent::sched::drive::gate::{Pane, Veto, LANDING};

/// Why the pane is not to be touched now, or `None` when it may be.
pub(super) fn not_now(p: &Pane) -> Option<Veto> {
    gate::not_now(p, marspot::host_load::BUSY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn resting() -> Pane {
        Pane {
            awaiting_user: true,
            user_here: false,
            work_in_flight: false,
            own_timer: false,
            idle_for: Duration::from_secs(600),
            since_last: None,
            move_in_flight: false,
            host_load: Some(4.0),
            helper_bound: false,
        }
    }

    #[test]
    fn rebalance_overloaded_is_the_host_s_busy_load() {
        assert_eq!(not_now(&Pane { host_load: Some(marspot::host_load::BUSY + 0.5), ..resting() }), Some(Veto::Overloaded));
        assert_eq!(not_now(&Pane { host_load: Some(marspot::host_load::BUSY), ..resting() }), None);
    }

    #[test]
    fn rebalance_leaves_a_helper_and_a_pane_with_live_helpers() {
        let roles = super::super::with_helpers::HelperRoles::of([(1, 0), (2, 0), (3, 2)]);
        let pane = |sid| Pane { helper_bound: roles.sits_out(sid), ..resting() };
        assert_eq!(not_now(&pane(1)), None);
        assert_eq!(not_now(&pane(2)), Some(Veto::HelperBound), "its helper is live");
        assert_eq!(not_now(&pane(3)), Some(Veto::HelperBound), "it is a helper");
    }

}
