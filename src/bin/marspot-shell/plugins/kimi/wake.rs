//! Waking an idle kimi that has mail: the wake line typed at its input
//! box, once per inbox.

use marspot_term::id_hash::{IdMap, IdSet};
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
    /// run is not typed at again, however many turns go by; mail that
    /// came between that and the next look is other mail.
    pub(super) fn wake(&mut self, host: &dyn PluginHost) {
        for (sid, pane) in &self.panes {
            let idle = pane.facts.as_ref().is_some_and(|f| f.status == Status::Idle);
            let mail = crate::plugins::peerbus::kimi_mail_waiting(*sid).map(|file| Mail { file, session: pane.session.clone() });
            let Some(mail) = due(&mut self.woken, *sid, mail, idle) else { continue };
            if !matches!(marspot::pane_read::composer_box_now(*sid), Ok(Some(typed)) if typed.is_empty()) {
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

/// The mail a pane is woken for: the file it waits in, and the session
/// that is to take it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Mail {
    file: crate::plugins::peerbus::KimiWaiting,
    session: Option<String>,
}

/// What pane `sid` is to be woken for now, when it has `mail` and its
/// session is or is not `idle`.
fn due(woken: &mut IdMap<u64, Mail>, sid: u64, mail: Option<Mail>, idle: bool) -> Option<Mail> {
    if mail.is_none() {
        woken.remove(&sid);
    }
    mail.filter(|m| idle && woken.get(&sid) != Some(m))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_is_woken_once_for_one_file_and_again_for_another_or_another_session() {
        let mail = |ino: u64, session: &str| Some(Mail { file: (ino, std::time::UNIX_EPOCH), session: Some(session.into()) });
        let mut woken = IdMap::default();
        let mut look = |mail: Option<Mail>, idle: bool| {
            let typed = due(&mut woken, 7, mail, idle);
            typed.map(|m| woken.insert(7, m)).is_some()
        };
        assert!(!look(mail(1, "a"), false), "busy: its turn may take it");
        assert!(look(mail(1, "a"), true));
        assert!(!look(mail(1, "a"), true));
        // the hook did not take it: the turn the line started is over
        assert!(!look(mail(1, "a"), false));
        assert!(!look(mail(1, "a"), true), "once, or it would start turn after turn");
        assert!(look(mail(2, "a"), true), "taken, and more came before anyone looked");
        assert!(look(mail(2, "b"), true), "moved into the session /new began");
        assert!(!look(None, true));
        assert!(look(mail(2, "b"), true));
    }
}
