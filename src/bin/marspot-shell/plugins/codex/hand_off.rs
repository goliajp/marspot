//! Handing a codex pane's conversation to another agent (RFC-009).

use super::{argv_thread_id, home_of, CodexPlugin};
use crate::plugins::{handoff, pidtree, LogLevel, PluginHost};

impl CodexPlugin {
    /// Move this pane's conversation to profile `n` of `to` (RFC-009).
    pub(super) fn hand_off(&mut self, host: &dyn PluginHost, sid: u64, to: handoff::Agent, n: u8) {
        let Some(pane) = self.panes.get(&sid).cloned() else {
            host.log(LogLevel::Warn, "handoff.no_codex", &format!("pane {sid}: no codex to hand off from"));
            return;
        };
        if crate::plugins::peerbus::identity_conflict(sid, pane.codex) {
            host.log(LogLevel::Warn, "handoff.identity_conflict", &format!("pane {sid}: codex thread is shared or from another project"));
            return;
        }
        let Some((_, dir)) = handoff::profiles(to).into_iter().find(|(p, _)| *p == n) else {
            host.log(LogLevel::Warn, "handoff.profile_gone", &format!("{} profile {n} no longer exists", to.key()));
            return;
        };
        let pid = pane.codex.pid;
        let Some(home) = home_of(pid) else { return };
        let views = crate::plugins::peerbus::threads();
        let bound = views.get(&sid).filter(|v| v.codex == pane.codex);
        let session_id = bound.map(|v| v.thread.clone()).or_else(|| argv_thread_id(pid));
        let cwd = pidtree::proc_cwd(pid).filter(|cwd| {
            session_id.is_some() || !self.panes.values().any(|other| {
                other.codex != pane.codex && pidtree::proc_cwd(other.codex.pid).as_ref() == Some(cwd)
            })
        });
        let leaving = handoff::Leaving {
            agent: handoff::Agent::Codex,
            proc: pane.codex,
            shell_pid: pane.shell_pid,
            home: bound.map_or(home, |v| v.home.clone()),
            session_id,
            cwd: cwd.map(|c| c.to_string_lossy().into_owned()),
            // codex panes are not sent the heads-up
            go_on: false,
            asked: true,
        };
        host.log(LogLevel::Info, "handoff.start", &format!("pane {sid} codex → {} P{n}: {leaving:?}", to.key()));
        let Some(op) = handoff::switch_op(sid, leaving, to, n, dir) else {
            host.log(LogLevel::Warn, "handoff.no_command", &format!("pane {sid}: cannot build the {} line", to.key()));
            return;
        };
        if let Err(e) = host.submit_pty_op(sid, op) {
            host.log(LogLevel::Warn, "handoff.submit_failed", &format!("pane {sid}: {e}"));
        }
    }
}
