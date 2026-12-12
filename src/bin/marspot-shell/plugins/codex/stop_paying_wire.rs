//! The credits rule over the plugin's panes: what each needs of a
//! target, whether it may switch, telling the sessions of the moves
//! ordered and starting each a minute later.

use marspot_term::id_hash::IdMap;

use marspot_proc::ProcId;

use super::CodexPlugin;
use super::alloc_decide::plain_rate;
use super::credits::Credit;
use super::pane::PaneCodex;
use super::stop_paying::{COOL_DOWN, Mover, need, say};
use super::stop_paying_timed::{Due, notice_body, tell};
use super::switch::{Switches, movable_argv};
use super::switch_rules::Order;
use crate::plugins::switch_guard::Gate;
use crate::plugins::PluginHost;
use marspot_agent::switch::rules::Row;

impl CodexPlugin {
    /// The credits rule over every codex pane, with what the allocation
    /// pass read of each account and pane; `bound` says whether peerbus
    /// knows a pane's thread for that codex, and whether it is idle.
    pub(super) fn stop_paying(&mut self, host: &dyn PluginHost, credit: Option<Credit>, bound: impl Fn(u64, ProcId) -> Option<bool>) {
        let Some(Credit { now, accts, rates }) = credit else { return };
        let mode = marspot::settings::get().sched.credits;
        let stay_h = crate::plugins::claudecode::allocation_level2::limits::current().dwell_h;
        let mut log = Vec::new();
        self.paying.follow_afters(&accts, now, &mut log);
        self.paying.forget(|sid| self.panes.contains_key(&sid), now);
        self.paying.forget_waiting(|sid| self.panes.contains_key(&sid));
        let mut sids: Vec<(u64, u8)> = self.panes.iter().filter_map(|(sid, p)| Some((*sid, p.profile?))).collect();
        marspot_sort::all(&mut sids);
        self.paying.note_on_credits(&sids, &accts, now, &mut log);
        let mut orders = Vec::new();
        for (sid, from) in sids {
            // a pane the allocation has not measured is taken at its default
            let rate = rates.get(&sid).copied().unwrap_or_else(plain_rate);
            let m = Mover { sid, from, need: need(stay_h, rate) };
            let (switches, panes) = (&self.switches, &self.panes);
            let ready = || auto_ready(switches, &bound, panes, sid);
            orders.extend(self.paying.decide(mode, &accts, now, m, ready, &mut log));
        }
        for o in orders {
            // a pane the table holds is not told of a move it will not make
            if self.permit(host, o.sid, Row::B3, o.from).is_none() {
                self.paying.undo(o.sid, &mut log, "rule");
                continue;
            }
            let codex = self.panes.get(&o.sid).map(|p| p.codex);
            // a pane without a codex to tell is never told: its move is called off at the deadline
            let delivered = codex.map_or_else(Default::default, |c| tell(o.sid, o.from, notice_body(o.from, o.to), c.pid));
            self.paying.told(o, now, codex, delivered, &mut log);
        }
        let typed_at = crate::plugins::cold_restore::hub_last_typed;
        let on = |sid| self.panes.get(&sid).and_then(|p| Some((p.profile?, p.codex)));
        for d in self.paying.due(now, typed_at, on) {
            match d {
                Due::Go(o, codex) => self.paying.going.push((o, codex)),
                Due::Off(o, why) => {
                    log.push(("quota.stop_paying.cancelled", format!("sid={} from=P{} to=P{} why={why}", o.sid, o.from, o.to)));
                    self.paying.undo(o.sid, &mut log, why);
                }
            }
        }
        for (o, codex) in std::mem::take(&mut self.paying.going) {
            let gate = match self.permit(host, o.sid, Row::B3, o.from) {
                Some(permit) => self.guard.count(host, o.sid, permit, (o.from, o.to), true),
                None => Gate::Off,
            };
            let permit = match gate {
                Gate::Go(permit) => permit,
                Gate::Wait => {
                    self.paying.going.push((o, codex));
                    continue;
                }
                Gate::Off => {
                    log.push(("quota.stop_paying.cancelled", format!("sid={} from=P{} to=P{} why=rule", o.sid, o.from, o.to)));
                    self.paying.undo(o.sid, &mut log, "rule");
                    continue;
                }
            };
            let running = match bound(o.sid, codex) {
                Some(idle) => format!("turn={}", u8::from(!idle)),
                None => "turn=-".to_string(),
            };
            log.push(("quota.stop_paying.switch", format!("sid={} from=P{} to=P{} running={running}", o.sid, o.from, o.to)));
            let dir = super::profile_dirs().into_iter().find(|(n, _)| *n == o.to).map(|(_, d)| d);
            let began = match dir {
                Some(dir) => self.begin_switch(o.sid, codex, o.to, dir, Order::Credits(permit)),
                None => false,
            };
            if !began {
                self.paying.undo(o.sid, &mut log, "cannot_begin");
            }
        }
        say(host, log);
    }
}

/// Why pane `sid` may not be switched by the rule, if it may not: the
/// cool-down, a command line the resume cannot stand in for, and a
/// thread peerbus does not know.  Whether it is busy does not matter.
fn auto_ready(
    switches: &Switches,
    bound: &impl Fn(u64, ProcId) -> Option<bool>,
    panes: &IdMap<u64, PaneCodex>,
    sid: u64,
) -> Result<(), &'static str> {
    let pane = panes.get(&sid).ok_or("gone")?;
    if switches.moving(sid) {
        return Err("switching");
    }
    if switches.began_within(sid, COOL_DOWN) {
        return Err("cool_down");
    }
    if !pane.argv.as_deref().is_some_and(movable_argv) {
        return Err("custom_command");
    }
    bound(sid, pane.codex).map(|_| ()).ok_or("thread_unknown")
}
