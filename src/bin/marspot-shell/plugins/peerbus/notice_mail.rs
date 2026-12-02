//! Notices that would otherwise end in a log line: an idle notice for
//! a subscriber, an idle notice for a session here that could not take
//! it, and a message a session here turned away.  Each goes through the
//! message process, whose record says what became of it, and which
//! keeps trying where trying again can help.

use std::path::Path;

use marspot_peer::json::{Value, obj};
use marspot_peer::mail::report;
use marspot_term::{lx_info, lx_warn};

use super::deliver;
use super::mail_proc;
use super::worker::Worker;

/// Send idle notice `line` for subscription `sub` to subscriber `to`:
/// by the message process, which writes the outcome to its record; by
/// this session's relay when no message process answers.
pub(super) fn idle_notice(relay: &Path, to: &str, sub: &str, line: &str, who: &str) {
    let req = obj([("op", "idle_notice".into()), ("sub", sub.into()), ("to", to.into()), ("line", line.trim_end().into())]);
    match report::ask(&mail_proc::dir(), &req.to_json()) {
        Ok(v) if v.get("ok").and_then(Value::bool) == Some(true) => {
            lx_info!("peerbus.idle_notice", "handed to the message process", session = who.to_string());
        }
        answer => {
            let why = match answer {
                Ok(v) => v.str_at("error").unwrap_or("refused").to_string(),
                Err(e) => e,
            };
            match deliver::send_line(relay, to, line) {
                Ok(()) => lx_info!("peerbus.idle_notice", "sent", session = who.to_string(), mail = why),
                Err(e) => lx_info!("peerbus.idle_notice_failed", &e, session = who.to_string(), to = to.to_string(), mail = why),
            }
        }
    }
}

impl Worker {
    /// Put marspot's notice `text` for the session in pane `sid` into
    /// the pane's record, which hands it over when the session can take
    /// it.  False when the pane has no address or the record refused.
    pub(super) fn notice_to_record(&self, sid: u64, text: &str) -> bool {
        let Some(pane) = self.pane_address(sid) else { return false };
        let req = obj([("op", "submit".into()), ("from", "marspot".into()), ("to", pane.into()), ("body", text.into()), ("expect_reply", false.into())]);
        match report::send_or_leave(&mail_proc::dir(), &req.to_json()) {
            Ok(Some(v)) if v.get("ok").and_then(Value::bool) != Some(true) => {
                lx_warn!("peerbus.notice.refused", v.str_at("error").unwrap_or("refused"), sid = sid);
                false
            }
            Ok(_) => true,
            Err(e) => {
                lx_warn!("peerbus.notice.lost", &e, sid = sid);
                false
            }
        }
    }

    /// The session in pane `sid` turned message `id` away for good: the
    /// record fails it and tells its sender.
    pub(super) fn report_refused(&self, sid: u64, id: Option<&str>, reason: &str) {
        let Some(id) = id.filter(|i| marspot_peer::mail::event::valid_id(i)) else { return };
        if self.pane_address(sid).is_none() {
            return;
        }
        let req = obj([("op", "report".into()), ("input", "refused".into()), ("id", id.into()), ("reason", reason.replace('\n', " ").into())]);
        let _ = report::send(&mail_proc::dir(), &req.to_json());
    }
}

#[cfg(test)]
#[path = "notice_mail_tests.rs"]
mod tests;
