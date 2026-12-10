//! A pane whose session this shell closed for good (a helper it
//! stopped): the message process is told at once, so what was sent to
//! the pane and never taken up fails within seconds and its senders
//! hear, instead of after the pane has been missed long enough to count
//! as closed.  The seconds are for a turn start reported after this
//! (codex's from the worker thread, an agent's from its hook): nothing
//! orders those reports before this one.

use marspot_peer::json::obj;
use marspot_peer::mail::report;
use marspot_peer::panes;
use marspot_term::lx_info;

use super::mail_proc;

/// The address pane `sid` has in this shell's pane table, while it has one.
pub(in crate::plugins) fn address_of(sid: u64) -> Option<String> {
    let table = panes::table_of(&super::owner())?;
    table.panes.into_iter().find(|p| p.sid == Some(sid)).and_then(|p| p.address).map(|a| format!("uds:{a}"))
}

/// Tell the message process the session at pane address `pane` is gone
/// for good.  A report no process takes waits in its outbox.
pub(in crate::plugins) fn tell(pane: &str) {
    let req = obj([("op", "report".into()), ("input", "pane_ended".into()), ("pane", pane.into())]);
    let answer = report::send(&mail_proc::dir(), &req.to_json());
    lx_info!("peerbus.mail.pane_ended", "the message process was told a pane's session ended", pane = pane.to_string(), answered = answer.is_some());
}
