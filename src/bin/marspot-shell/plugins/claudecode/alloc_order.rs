//! The planner's orders, carried out by the main thread, and the one
//! way a live executor changes today's rule.
//!
//! An order is a timed restart whose notice went out a minute before:
//! it is made while switching is set to live, whatever runs in the
//! pane, unless a move is already on its way, the target refused the
//! pane since the scan or the day's switches are used up, which holds
//! no order that averts a refusal (`Order::exempt`).  Its start is
//! reported back to the executor, and so is each pass its countdown
//! runs, for the executor to order it again on its next scan.

use marspot::settings::Rebalance;

use super::allocation_exec;
use super::allocation_view::View;
use super::rebalance::Veto;
use super::*;

pub(super) use marspot_agent::sched::drive::gate::order_veto;

/// Today's rule still moves panes to save lapsing quota: the planner's
/// executor is not acting, or switching is not set to live.
pub(super) fn waste_is_today_s(plan_live: bool, mode: Rebalance) -> bool {
    marspot_agent::sched::drive::gate::waste_is_today_s(plan_live, mode == Rebalance::Live)
}

impl ClaudecodePlugin {
    /// Make the switch the planner's executor ordered for `sid`, if any
    /// and if switching is live.  True when the switch was started.
    #[allow(clippy::too_many_arguments)] // one order and the pane's state around it
    pub(super) fn follow_plan(&mut self, host: &dyn PluginHost, view: &mut View, plan: &mut leave_early::Plan, result: &ScanResult, sid: u64, meta: &BindMeta, model: Option<&str>, choice: &CliChoice, in_flight: bool, mode: Rebalance) -> bool {
        let Some(o) = result.plan_orders.iter().find(|o| o.sid == sid).copied() else { return false };
        let from = meta.profile_num;
        // the order names the account as the planner does: the first number logged in to it
        if mode != Rebalance::Live || super::allocation_inputs::first_of(&result.profiles, from) != o.from {
            return false;
        }
        let status = host.pane_status(o.sid).ok().flatten();
        let pane = self.resting(status.as_ref(), o.sid, meta, result, in_flight, None);
        let refused = plan.rooms().iter().find(|(n, _)| *n == o.to).is_none_or(|(_, r)| r.refused_for(model));
        let line = format!("sid={} P{from} → P{} account=P{} timed", o.sid, o.to, o.from);
        if let Some(v) = order_veto(&pane, refused).or((!o.exempt && !self.day_left.order_ok()).then_some(Veto::DayFull)) {
            host.log(LogLevel::Info, "sched.switch.held", &format!("{line}: {}", v.phrase()));
            return false;
        }
        let permit = match self.counted_down(host, o.sid, marspot_agent::switch::rules::Row::A5, (from, o.to), true) {
            super::countdown_glue::Gate::Go(permit) => permit,
            // the executor hands the order over again on its next scan
            super::countdown_glue::Gate::Wait => {
                allocation_exec::counting(o.sid);
                return false;
            }
            super::countdown_glue::Gate::Off => return false,
        };
        let at = rooms::unix_now();
        let leave = marspot_agent::switch::rules::Leave::Unasked(permit);
        if !self.start_profile_cycle_to(host, o.sid, meta.clone(), o.to, Some(allocation_exec::say::after_switch(from, o.to)), choice.clone(), leave) {
            return false;
        }
        allocation_exec::started(o.sid, at);
        host.log(LogLevel::Info, "sched.switch.done", &line);
        self.rebalanced.insert(o.sid, (Instant::now(), o.to));
        plan.place(o.to, model, plan.speed_of(o.sid));
        view.placed(o.sid, o.to);
        let why = if o.exempt { marspot_agent::sched::drive::clock::EXEMPT_ORDER } else { "plan" };
        self.record_moved(host, o.sid, from, o.to, allocation_view::class_of_judged(model), why, None, None);
        true
    }
}

#[cfg(test)]
#[path = "alloc_order_tests.rs"]
mod tests;
