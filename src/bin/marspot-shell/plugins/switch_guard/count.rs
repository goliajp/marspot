//! The countdown before an automatic move of a codex, gemini or kimi
//! pane, kept as claude's is (`claudecode::countdown`): five seconds
//! with a card over the pane, started over by typing for a minute at
//! most, a cancel holding the row for 3, 10 and 30 minutes and then
//! stopping it.  Every step is said in the log with its row.

use marspot::shell_proto::{CancelBy, CountdownEnd};
use marspot::ui::strings::Msg;
use marspot_agent::switch::rules::Permit;

use super::Guard;
use crate::plugins::claudecode::countdown::{self, Running, Step, SECS};
use crate::plugins::claudecode::rooms::unix_now;
use crate::plugins::pty_op::busy::countdown::{self as wire, CountdownDecl};
use crate::plugins::{LogLevel, PluginHost};

/// What a path does about its move on this pass.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Gate {
    /// Move now, with the table's leave.
    Go(Permit),
    /// Not yet: a count runs, or the path is not ready.
    Wait,
    /// A cancel holds the move.
    Off,
}

fn now_ms() -> u64 {
    crate::plugins::pty_op::busy::now_ms(std::time::SystemTime::now())
}

impl Guard {
    /// The move `permit` lets go, of pane `sid` from `from` to `to`,
    /// after its countdown when it has one.  With `may_end` false the
    /// count may start but does not end: the path is not ready yet.
    pub(crate) fn count(&mut self, host: &dyn PluginHost, sid: u64, permit: Permit, (from, to): (u8, u8), may_end: bool) -> Gate {
        let row = permit.row();
        let (blocked, judged) = self.counts.blocked(sid, row, unix_now());
        if let Some(n) = judged {
            host.log(LogLevel::Info, "svc.switch.retry.judged", &format!("sid={sid} row={} n={n} still=1", row.id()));
        }
        if blocked {
            return Gate::Off;
        }
        if !permit.countdown() || !countdown::counting() {
            return if may_end { Gate::Go(permit) } else { Gate::Wait };
        }
        let typed = crate::plugins::cold_restore::hub_last_typed_ms(sid);
        match self.counts.ask(sid, row, (from, to), now_ms(), typed, may_end) {
            Step::Blocked | Step::Declined { fresh: false } => Gate::Off,
            Step::Declined { fresh: true } => {
                wire::declare(sid, CountdownDecl::End(CountdownEnd::Withdrawn));
                let line = format!("sid={sid} row={} from=P{from} to=P{to} why=changing_hands", row.id());
                host.log(LogLevel::Info, "svc.switch.countdown.declined", &line);
                Gate::Off
            }
            Step::Wait => Gate::Wait,
            Step::Count { restarted } => {
                let r = self.counts.running[&sid].clone();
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
                Gate::Go(permit)
            }
        }
    }

    pub(super) fn withdraw(&mut self, host: &dyn PluginHost, sid: u64, why: &str) {
        if let Some(r) = self.counts.withdraw(sid) {
            withdrawn(host, sid, &r, why);
        }
    }

    /// The person placed pane `sid` or started its agent (`by`): a
    /// count over it is cancelled, its retries start afresh.
    pub(super) fn person_moved(&mut self, host: &dyn PluginHost, sid: u64, by: &str) {
        if let Some(r) = self.counts.withdraw(sid) {
            wire::declare(sid, CountdownDecl::End(CountdownEnd::Cancelled));
            host.log(LogLevel::Info, "svc.switch.countdown.cancelled", &format!("sid={sid} row={} by={by} n=0", r.row.id()));
        }
        for row in self.counts.forget_pane(sid) {
            host.log(LogLevel::Info, "svc.switch.retry.dropped", &format!("sid={sid} row={} why={by}", row.id()));
        }
    }

    /// Before a pass judges anything: what the core said of the counts
    /// over the panes `ours` names, each running agent `pid_of`.
    pub(crate) fn inbox(&mut self, host: &dyn PluginHost, ours: impl Fn(u64) -> bool, pid_of: impl Fn(u64) -> Option<i32>) {
        let counts = &self.counts;
        let mine = |sid| ours(sid) || counts.running.contains_key(&sid);
        let (shown, cancels) = (wire::take_shown(&mine), wire::take_cancels(&mine));
        for (sid, started) in shown {
            self.counts.shown(sid, started);
        }
        for (sid, by) in cancels {
            self.cancelled(host, sid, by, pid_of(sid).unwrap_or(0));
        }
    }

    fn cancelled(&mut self, host: &dyn PluginHost, sid: u64, by: CancelBy, pid: i32) {
        let now = unix_now();
        let Some((r, retry)) = self.counts.cancel(sid, now, pid) else {
            if let Some(row) = self.counts.late.cancelled(sid, now_ms()) {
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
        self.fact(host, sid, "countdown_cancelled", Some(r.from), detail);
    }

    /// `badge`, with a note when automatic moves of pane `sid` stopped
    /// after a fourth cancel, or a cancel came after the move started.
    pub(crate) fn noted(&self, sid: u64, badge: String) -> String {
        let note = match (self.counts.stopped(sid), self.counts.late.showing(sid, now_ms())) {
            (true, _) => Msg::SwitchStopped,
            (false, true) => Msg::CountdownTooLate,
            (false, false) => return badge,
        };
        format!("{badge} · {}", marspot::ui::strings::t(note))
    }

    /// After a pass over the panes `live` names, each running agent
    /// `pid_of`: counts no path asked for are taken back, retries no
    /// longer needed dropped, and what changed written.
    pub(crate) fn end_pass(&mut self, host: &dyn PluginHost, live: impl Fn(u64) -> bool, pid_of: impl Fn(u64) -> Option<i32>) {
        for (sid, row) in self.counts.unseen(now_ms()) {
            host.log(LogLevel::Info, "svc.switch.countdown.unseen", &format!("sid={sid} row={}", row.id()));
        }
        let (withdrawn_now, dropped) = self.counts.end_pass(unix_now());
        for (sid, r) in withdrawn_now {
            withdrawn(host, sid, &r, "not_needed");
        }
        for (sid, row, _) in dropped {
            host.log(LogLevel::Info, "svc.switch.retry.dropped", &format!("sid={sid} row={} why=not_needed", row.id()));
        }
        for sid in self.counts.exited(&pid_of) {
            self.person_moved(host, sid, "exited");
        }
        self.retain(live);
        self.say_protected(host);
        self.persist(host);
    }

    #[cfg(test)]
    pub(crate) fn running_row(&self, sid: u64) -> Option<marspot_agent::switch::rules::Row> {
        self.counts.running.get(&sid).map(|r| r.row)
    }
}

fn withdrawn(host: &dyn PluginHost, sid: u64, r: &Running, why: &str) {
    wire::declare(sid, CountdownDecl::End(CountdownEnd::Withdrawn));
    host.log(LogLevel::Info, "svc.switch.countdown.withdrawn", &format!("sid={sid} row={} why={why}", r.row.id()));
}
