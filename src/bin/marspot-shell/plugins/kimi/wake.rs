//! Waking an idle kimi that has mail: the wake line typed at its input
//! box, once per inbox.

use marspot_term::id_hash::IdSet;
use std::time::Duration;

use super::{peer, KimiPlugin, Status};
use crate::plugins::{pty_op, LogLevel, PluginHost};

impl KimiPlugin {
    /// Type the wake line into every idle pane that has mail and has
    /// not been woken for it.
    ///
    /// Only where the session's record says idle, which rules out a
    /// turn and a pending approval, and the screen shows kimi's input
    /// box with nothing typed in it, which rules out a dialog and the
    /// person's own half-written line.  Once per inbox: a pane stays
    /// marked until its mail has been taken, so a hook that does not
    /// run is not typed at again; mail that came between that and the
    /// next look is other mail.
    pub(super) fn wake(&mut self, host: &dyn PluginHost) {
        for (sid, pane) in &self.panes {
            let idle = pane.facts.as_ref().is_some_and(|f| f.status == Status::Idle);
            let Some(mail) = crate::plugins::peerbus::kimi_mail_waiting(*sid).filter(|_| idle) else {
                self.woken.remove(sid);
                continue;
            };
            if self.woken.get(sid) == Some(&mail) || !matches!(marspot::pane_read::composer_box_now(*sid), Ok(Some(typed)) if typed.is_empty()) {
                continue;
            }
            match host.submit_pty_op(*sid, wake_op()) {
                Ok(()) => {
                    self.woken.insert(*sid, mail);
                    host.log(LogLevel::Info, "wake", &format!("sid={sid}: mail is waiting for an idle session"));
                }
                Err(e) => host.log(LogLevel::Warn, "wake.submit_failed", &format!("sid={sid}: {e}")),
            }
        }
        self.woken.retain(|sid, _| self.panes.contains_key(sid));
    }
}


/// The wake line typed and sent.  In two writes with a pause between:
/// a line that arrives together with its return reads as pasted text.
fn wake_op() -> pty_op::PtyOp {
    pty_op::PtyOp::new("kimi.wake")
        .step(pty_op::Step::send(peer::WAKE_LINE.as_bytes().to_vec()).named("type"))
        .step(pty_op::Step::settle(Duration::from_millis(300)).named("type_settle"))
        .step(pty_op::Step::send(b"\r".to_vec()).named("submit"))
}

/// Putting kimi back in panes whose session process started afresh, on
/// the session each pane last ran (`plugins::cold_resume`).
impl KimiPlugin {
    pub(super) fn cold_tick(&mut self, host: &dyn PluginHost, obs: &crate::observe::Observation) {
        use crate::plugins::cold_resume::Bound;
        let bound: Vec<Bound> = self
            .panes
            .iter()
            .filter_map(|(sid, p)| Some(Bound { sid: *sid, session: p.session.clone()?, home: p.home.to_str()?.to_string(), cwd: p.cwd.clone(), model: None }))
            .collect();
        let with: IdSet<u64> = self.panes.keys().copied().collect();
        self.cold.tick(host, obs, &bound, &with);
    }
}
