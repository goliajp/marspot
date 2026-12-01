//! The countdown before an automatic move of a claude pane, as the
//! passes run it: a path asks [`ClaudecodePlugin::counted_down`] at the
//! moment it would move the pane, and moves only on [`Gate::Go`].  What
//! is kept is in `countdown`; what the core is told and says back goes
//! through `pty_op::busy::countdown`.  Every step is said in the log
//! (`svc.switch.countdown.*`, `svc.switch.retry.*`) with its row, and a
//! cancel is also a fact in the event log (`countdown_cancelled`).  A
//! cancel that comes after the count ran out is said as `cancel_late`
//! and shown on the pane's badge (`countdown_late`).

use marspot::shell_proto::{CancelBy, CountdownEnd};
use marspot_agent::switch::rules::{Permit, Row};

use super::allocation_events::Event;
use super::countdown::{Running, Step, SECS};
use super::*;
use crate::plugins::pty_op::busy::countdown::{self as wire, CountdownDecl};

/// Where the retry table is kept, beside the picks.
pub(super) const FILE: &str = "switch_retry.tsv";

/// What a path does about its move on this pass.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Gate {
    /// The count ran out and the table, read again, lets it go: move now.
    Go(Permit),
    /// The count runs: not yet.
    Wait,
    /// A cancel holds the move: call off what was announced.
    Off,
}

fn now_ms() -> u64 {
    crate::plugins::pty_op::busy::now_ms(std::time::SystemTime::now())
}

impl ClaudecodePlugin {
    /// Whether a cancel holds `row` of pane `sid` now; a retry that came
    /// due is said as judged again, once.
    pub(super) fn countdown_blocked(&mut self, host: &dyn PluginHost, sid: u64, row: Row) -> bool {
        let now = rooms::unix_now();
        let (blocked, judged) = self.rules.counts.blocked(sid, row, now);
        if let Some(n) = judged {
            host.log(LogLevel::Info, "svc.switch.retry.judged", &format!("sid={sid} row={} n={n} still=1", row.id()));
        }
        blocked
    }

    /// The move of pane `sid` by `row`, from `from` to `to`, after its
    /// countdown, with the table's leave read again as it goes.  With
    /// `may_end` false the count may start but does not end: the path is
    /// not ready to move yet.
    pub(super) fn counted_down(&mut self, host: &dyn PluginHost, sid: u64, row: Row, (from, to): (u8, u8), may_end: bool) -> Gate {
        if self.countdown_blocked(host, sid, row) {
            return Gate::Off;
        }
        if !super::countdown::counting() {
            return if may_end { self.go(host, sid, row, from) } else { Gate::Wait };
        }
        let typed = crate::plugins::cold_restore::hub_last_typed_ms(sid);
        match self.rules.counts.ask(sid, row, (from, to), now_ms(), typed, may_end) {
            Step::Blocked | Step::Declined { fresh: false } => Gate::Off,
            Step::Declined { fresh: true } => {
                wire::declare(sid, CountdownDecl::End(CountdownEnd::Withdrawn));
                let line = format!("sid={sid} row={} from=P{from} to=P{to} why=changing_hands", row.id());
                host.log(LogLevel::Info, "svc.switch.countdown.declined", &line);
                Gate::Off
            }
            Step::Wait => Gate::Wait,
            Step::Count { restarted } => {
                let r = self.rules.counts.running[&sid].clone();
                wire::declare(sid, CountdownDecl::Count(r.card()));
                let deadline = (r.started_ms / 1000) as i64 + SECS as i64;
                let line = format!("sid={sid} row={} from=P{from} to=P{to} secs={SECS} deadline={deadline} restarted={}", row.id(), u8::from(restarted));
                host.log(LogLevel::Info, "svc.switch.countdown.shown", &line);
                Gate::Wait
            }
            Step::Done(r) => {
                wire::declare(sid, CountdownDecl::End(CountdownEnd::Done));
                let line = format!("sid={sid} row={} from=P{from} to=P{to} pushed_s={}", row.id(), r.pushed_s());
                host.log(LogLevel::Info, "svc.switch.countdown.done", &line);
                self.go(host, sid, row, from)
            }
        }
    }

    fn go(&mut self, host: &dyn PluginHost, sid: u64, row: Row, from: u8) -> Gate {
        self.permit_now(host, sid, row, from).map_or(Gate::Off, Gate::Go)
    }

    /// The count over `sid` is taken back for `why`, if one runs.
    pub(super) fn countdown_withdraw(&mut self, host: &dyn PluginHost, sid: u64, why: &str) {
        if let Some(r) = self.rules.counts.withdraw(sid) {
            self.withdrawn(host, sid, &r, why);
        }
    }

    fn withdrawn(&self, host: &dyn PluginHost, sid: u64, r: &Running, why: &str) {
        wire::declare(sid, CountdownDecl::End(CountdownEnd::Withdrawn));
        host.log(LogLevel::Info, "svc.switch.countdown.withdrawn", &format!("sid={sid} row={} why={why}", r.row.id()));
    }

    /// The person placed pane `sid` or started its agent (`by`): that
    /// cancels a count over it, and its retries start afresh once the
    /// hold ends.
    pub(super) fn countdown_person(&mut self, host: &dyn PluginHost, sid: u64, by: &str) {
        if let Some(r) = self.rules.counts.withdraw(sid) {
            wire::declare(sid, CountdownDecl::End(CountdownEnd::Cancelled));
            host.log(LogLevel::Info, "svc.switch.countdown.cancelled", &format!("sid={sid} row={} by={by} n=0", r.row.id()));
        }
        for row in self.rules.counts.forget_pane(sid) {
            host.log(LogLevel::Info, "svc.switch.retry.dropped", &format!("sid={sid} row={} why={by}", row.id()));
        }
    }

    /// Before a pass judges anything: the core's cancels and what it drew.
    pub(super) fn countdown_inbox(&mut self, host: &dyn PluginHost) {
        let (meta, counts) = (&self.last_meta, &self.rules.counts);
        let ours = |sid| meta.contains_key(&sid) || counts.running.contains_key(&sid);
        let (shown, cancels) = (wire::take_shown(ours), wire::take_cancels(ours));
        for (sid, started) in shown {
            self.rules.counts.shown(sid, started);
        }
        for (sid, by) in cancels {
            self.countdown_cancelled(host, sid, by);
        }
    }

    fn countdown_cancelled(&mut self, host: &dyn PluginHost, sid: u64, by: CancelBy) {
        let now = rooms::unix_now();
        let pid = self.last_meta.get(&sid).map_or(0, |m| m.claude.pid);
        let Some((r, retry)) = self.rules.counts.cancel(sid, now, pid) else {
            // the count ran out before the cancel came: the badge says the move had already started
            if let Some(row) = self.rules.counts.late.cancelled(sid, now_ms()) {
                host.log(LogLevel::Info, "svc.switch.countdown.cancel_late", &format!("sid={sid} row={} by={}", row.id(), by.word()));
            }
            return;
        };
        let row = r.row.id();
        host.log(LogLevel::Info, "svc.switch.countdown.cancelled", &format!("sid={sid} row={row} by={} n={}", by.word(), retry.n));
        match retry.due {
            Some(due) => host.log(LogLevel::Info, "svc.switch.retry.scheduled", &format!("sid={sid} row={row} n={} due={due}", retry.n)),
            None => host.log(LogLevel::Info, "svc.switch.retry.gave_up", &format!("sid={sid} row={row} n={} from=P{} to=P{}", retry.n, r.from, r.to)),
        }
        let detail = format!("row={row} by={} n={} from=P{} to=P{}", by.word(), retry.n, r.from, r.to);
        let ev = Event { at: now, sid, kind: "countdown_cancelled".into(), profile: Some(r.from), class: "-".into(), detail };
        if let Err(e) = self.alloc_moved.log().append(&ev) {
            host.log(LogLevel::Warn, "alloc.events_failed", &format!("{e}"));
        }
    }

    /// After a pass: counts no path asked for are taken back, a count
    /// the core never said it drew is said, retries no longer needed
    /// (not asked about, the claude exited, the pane out of trouble) are
    /// dropped, and the table is written when it changed.
    pub(super) fn countdown_pass_end(&mut self, host: &dyn PluginHost, result: &ScanResult) {
        for (sid, row) in self.rules.counts.unseen(now_ms()) {
            host.log(LogLevel::Info, "svc.switch.countdown.unseen", &format!("sid={sid} row={}", row.id()));
        }
        let (withdrawn, dropped) = self.rules.counts.end_pass(rooms::unix_now());
        for (sid, r) in withdrawn {
            self.withdrawn(host, sid, &r, "not_needed");
        }
        for (sid, row, _) in dropped {
            host.log(LogLevel::Info, "svc.switch.retry.dropped", &format!("sid={sid} row={} why=not_needed", row.id()));
        }
        for sid in self.rules.counts.exited(|sid| result.new_meta.get(&sid).map(|m| m.claude.pid)) {
            self.countdown_person(host, sid, "exited");
        }
        let stranded = &self.stranded;
        let healed: Vec<u64> = result.new_meta.keys().copied().filter(|sid| !stranded.contains_key(sid)).collect();
        for sid in healed {
            for row in self.rules.counts.forget_rows(sid, &[Row::A1, Row::A2]) {
                host.log(LogLevel::Info, "svc.switch.retry.dropped", &format!("sid={sid} row={} why=not_out", row.id()));
            }
        }
        self.persist_counts(host);
    }

    pub(super) fn load_counts(&mut self, host: &dyn PluginHost) {
        let Ok(dir) = host.state_dir() else { return };
        if let Ok(text) = std::fs::read_to_string(dir.join(FILE)) {
            self.rules.counts = super::countdown::Counts::decode(&text);
        }
    }

    fn persist_counts(&mut self, host: &dyn PluginHost) {
        if !std::mem::take(&mut self.rules.counts.dirty) {
            return;
        }
        let Ok(dir) = host.state_dir() else { return };
        if let Err(e) = std::fs::write(dir.join(FILE), self.rules.counts.encode()) {
            host.log(LogLevel::Warn, "svc.switch.retry.persist_failed", &format!("{e}"));
        }
    }
}
