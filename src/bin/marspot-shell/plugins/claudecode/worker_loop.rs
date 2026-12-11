//! The scan worker's thread.

use marspot_term::id_hash::IdMap;
use marspot_chan::{Receiver, Sender};

use super::allocation_adapter::{Allocation, events_dir};
use super::allocation_forecast::Forecasting;
use super::allocation_inputs::{LogoutsFile, MarksFile, seen_logged_out, snapshot};
use super::allocation_level1::ClassPlan;
use super::allocation_level2::PanePlan;
use super::allocation_more::Hold;
use super::*;

/// Worker thread entry.  Lives until the request channel is dropped
/// (which `stop()` triggers by clearing `scan_req_tx`).
pub(super) fn worker_main(
    mut ctx: WorkerCtx,
    req_rx: Receiver<Option<u64>>,
    res_tx: Sender<ScanResult>,
) {
    ctx.caches.trends.load();
    ctx.caches.panels.first.load();
    let state = marspot::paths::state_root();
    let mut allocation = Allocation::new(events_dir(&state));
    let mut forecast = Forecasting::new(&state);
    let mut class_plan = ClassPlan::default();
    let mut pane_plan = PanePlan::new(&state);
    let mut marks = MarksFile::new(state.join("plugins").join("claudecode"));
    let mut logouts = LogoutsFile::new(state.join("plugins").join("claudecode"));
    let mut unattributed = super::allocation_attrib::Unattributed::default();
    while let Ok(focus) = req_rx.recv() {
        // Deliberately outside `scan_once`: this one reaches out of
        // marspot and edits Claude Code's settings, and `scan_once`
        // is called directly by tests that have no business doing
        // that to the machine they run on.  The tick owns it.
        for line in ctx.reconcile_statusline() {
            marspot::lx_info!("plugin.claudecode.statusline_hook", &line);
        }
        let mut result = ctx.scan_once(&crate::observe::shared().latest());
        let now = rooms::unix_now();
        let settings = marspot::settings::get();
        let setting_live = settings.cc_rebalance == marspot::settings::Rebalance::Live;
        allocation.set_live(setting_live, now);
        let mut snap = snapshot(&result, &ctx.seen, marks.read(now), now);
        seen_logged_out(&mut snap.accounts, logouts.read());
        let mut lines = allocation.logins(&result.profiles, now);
        if let Some(usage) = result.usage.as_ref() {
            lines.extend(unattributed.lines(super::allocation_attrib::unattributed(&result.profiles, &super::profiles::login_ids(), usage)));
        }
        lines.extend(allocation.settled(&mut snap.accounts, now));
        let held = holds(&result, focus);
        lines.extend(allocation.read_turns(&snap, &held));
        lines.extend(allocation.observe(&snap));
        allocation.attended(now, &mut lines);
        lines.extend(allocation.record_more(&snap, &held));
        super::allocation_exec::publish_open(&allocation, &snap, &held);
        for (tag, line) in lines {
            marspot::lx_info!(&*format!("plugin.claudecode.{tag}"), &line);
        }
        for line in forecast.scan(&allocation.events, &snap.live, now).into_iter().flatten() {
            marspot::lx_info!("sched.forecast", &line);
        }
        if let Some(view) = allocation.view.as_ref() {
            for (tag, line) in class_plan.scan(&snap.accounts, view, forecast.last(), allocation.slope_f(), now) {
                marspot::lx_info!(tag, &line);
            }
        }
        if let Some(mut view) = allocation.view.take() {
            pane_plan.focus = focus;
            for (tag, line) in pane_plan.scan(&mut allocation, &snap, &view, forecast.last(), class_plan.last()) {
                marspot::lx_info!(tag, &line);
            }
            view.spread = pane_plan.spread_moves();
            allocation.view = Some(view);
        }
        let person = super::allocation_exec::Person::of(&settings.sched);
        let (orders, live, exec_lines) = pane_plan.execute(&mut allocation, &snap, &held, setting_live, person);
        for (tag, line) in exec_lines {
            marspot::lx_info!(tag, &line);
        }
        (result.plan_orders, result.plan_live) = (orders, live);
        result.alloc = allocation.view.take();
        let fleet_cap = super::allocation_level2::limits::current().fleet_per_day;
        (result.scan, result.day_left) = allocation.hand_over(result.alloc.as_ref(), &result.plan_orders, fleet_cap);
        if res_tx.send(result).is_err() {
            // Main side hung up; nothing left to do.
            break;
        }
    }
}

/// What each bound pane has that would hold a move, besides its transcript.
pub(super) fn holds(result: &ScanResult, focus: Option<u64>) -> IdMap<u64, Hold> {
    let hold = |sid: u64, m: &BindMeta| {
        let vetoes = result.new_vetoes.get(&sid).copied();
        let typed_at = crate::plugins::cold_restore::hub_last_typed(sid);
        Hold { child: vetoes.map(|v| v.0), timer: vetoes.map(|v| v.1), helpers: result.helpers.sits_out(sid), focus: focus == Some(sid), claude_pid: m.claude.pid, typed_at }
    };
    result.new_meta.iter().map(|(sid, m)| (*sid, hold(*sid, m))).collect()
}
