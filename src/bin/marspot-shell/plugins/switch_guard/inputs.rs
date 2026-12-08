//! What the guard takes from elsewhere before a pass judges: panes a
//! person handed to this agent from another (the table's M4, held as a
//! pick), and the end of a turn the person started, as the agent's own
//! hook reported it.

use super::holds::By;
use super::turn_ends::secs;
use super::Guard;
use crate::plugins::handoff::{self, handed};
use crate::plugins::{LogLevel, PluginHost};

impl Guard {
    /// Panes a person handed to `me` from another agent's menu are held
    /// where they put them, as a pick of the account handed to.  The
    /// agent they left was another kind, so what this one shows counts
    /// though it was up before the pick was noted.
    pub(crate) fn take_handed(&mut self, host: &dyn PluginHost, me: handoff::Agent) {
        for h in handed::take(me) {
            let line = format!("sid={} agent={} account=P{} at={}: handed here by hand, held as a pick", h.sid, me.key(), h.profile, h.at);
            host.log(LogLevel::Info, "svc.switch.handed", &line);
            self.picked(host, h.sid, h.profile);
            self.holds.shown_from_any(h.sid);
        }
    }

    /// When the last turn of `session` in pane `sid` ended that the
    /// person started, as the agent's hook told the message process:
    /// any turn when `every`, else one no message started.  Read
    /// only while a start by hand holds the pane.
    pub(crate) fn hook_done(&mut self, sid: u64, session: Option<&str>, every: bool) -> Option<i64> {
        if !matches!(self.holds.held(sid), Some((By::Hand(_), _))) {
            return None;
        }
        let ends = self.turns.ended(session?)?;
        (if every { ends.ended_at } else { ends.own_ended_at }).map(secs)
    }
}
