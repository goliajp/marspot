//! A pane's conversation handed from claude to another agent.

use super::*;

impl ClaudecodePlugin {
    /// Move this pane's conversation to profile `n` of `to` (RFC-009).
    pub(super) fn hand_off(&mut self, host: &dyn PluginHost, sid: u64, to: crate::plugins::handoff::Agent, n: u8) {
        use crate::plugins::handoff;
        let Some(meta) = self.last_meta.get(&sid).cloned() else {
            host.log(LogLevel::Warn, "handoff.no_bind", &format!("pane {sid}: no claude to hand off from"));
            return;
        };
        let Some((_, dir)) = handoff::profiles(to).into_iter().find(|(p, _)| *p == n) else {
            host.log(LogLevel::Warn, "handoff.profile_gone", &format!("{} profile {n} no longer exists", to.key()));
            return;
        };
        if !still_claude(meta.claude) {
            let msg = format!("pane {sid}: pid {} is not that claude any more", meta.claude.pid);
            host.log(LogLevel::Warn, "handoff.pid_no_longer_claude", &msg);
            return;
        }
        let leaving = handoff::Leaving {
            agent: handoff::Agent::Claude,
            proc: meta.claude,
            shell_pid: shell_pid_for(sid),
            home: config_dir_or_default(meta.config_dir.as_deref()),
            session_id: Some(meta.uuid.clone()),
            cwd: None,
            go_on: self.heads_up.get(&sid).is_some_and(|h| h.landed_on(meta.profile_num)),
            asked: true,
        };
        host.log(LogLevel::Info, "handoff.start", &format!("pane {sid} claude → {} P{n}: {leaving:?}", to.key()));
        let Some(op) = handoff::switch_op(sid, leaving, to, n, dir) else {
            host.log(LogLevel::Warn, "handoff.no_command", &format!("pane {sid}: cannot build the {} line", to.key()));
            return;
        };
        if let Err(e) = host.submit_pty_op(sid, op) {
            host.log(LogLevel::Warn, "handoff.submit_failed", &format!("pane {sid}: {e}"));
        }
    }
}
