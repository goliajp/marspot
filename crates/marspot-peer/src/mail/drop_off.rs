//! A message for a pane address nobody takes connections on: its
//! message process is restarting or handing over, or listens for more
//! panes than it may.  The message goes into the record all the same,
//! through the control socket, or through the outbox the next process
//! reads; never around the record into the session's own inbox, where
//! nothing would carry its answer back.

use crate::json::{Value, obj};
use crate::panes;

use super::{pane_box, post, report};

/// What became of a message dropped off for its pane's message process.
#[derive(Debug, PartialEq, Eq)]
pub enum Dropped {
    /// The record took it.
    Taken,
    /// It waits in the outbox for the next message process.
    Queued,
}

/// Put message frame `line` for the pane at `address` into that pane's
/// record.  `Err` says why it went nowhere.
pub fn submit(address: &str, line: &str) -> Result<Dropped, String> {
    let (dir, req) = request(address, line)?;
    answered(report::send_or_leave(&dir, &req)?)
}

/// What an answer to a submit says; None: it waits in the outbox.
pub fn answered(answer: Option<Value>) -> Result<Dropped, String> {
    match answer {
        Some(v) if v.get("ok").and_then(Value::bool) == Some(true) => Ok(Dropped::Taken),
        Some(v) => Err(v.str_at("error").unwrap_or("refused").to_string()),
        None => Ok(Dropped::Queued),
    }
}

/// The receipt that tells the sender of message `id`, meant for the pane
/// at `to` (`uds:` form), that the record refused it and why.
pub fn refused(to: &str, id: &str, why: &str) -> String {
    let short = id.get(..8).unwrap_or(id);
    let reason = format!("message {short} was not delivered: marspot's record of that pane refused it ({why}). Send it again later");
    crate::frame::receipt_line(crate::frame::Receipt::Refused, to, Some(id), &reason)
}

/// Why an answer to a submit refuses it, if it does.
pub fn refusal(answer: &str) -> Option<String> {
    let v = crate::json::parse(answer.trim_end()).ok()?;
    answered(Some(v)).err()
}

/// The message process's directory for the pane at `address`, and the
/// submit request that puts message frame `line` into its record.
pub fn request(address: &str, line: &str) -> Result<(std::path::PathBuf, String), String> {
    let (_, owner) = panes::at_address(address).ok_or("no live marspot lists that pane address")?;
    let live = post::live_panes();
    let from = crate::frame::parse_line(line.trim_end()).ok().and_then(|f| match f {
        crate::frame::Inbound::User(u) => u.from,
        _ => None,
    });
    let line = from.and_then(|f| post::from_pane(line, &f, &live)).unwrap_or_else(|| line.to_string());
    let s = pane_box::submission(&line, &format!("uds:{address}")).ok_or("only a message can wait for a pane")?;
    let mut req = obj([
        ("op", "submit".into()),
        ("id", s.id.as_str().into()),
        ("from", s.from.as_str().into()),
        ("to", s.to.as_str().into()),
        ("body", s.body.as_str().into()),
        ("expect_reply", s.expect_reply.into()),
    ]);
    if let Some(q) = &s.in_reply_to {
        req.set("in_reply_to", q.as_str().into());
    }
    if let Some(n) = &s.name {
        req.set("name", n.as_str().into());
    }
    Ok((panes::mail_dir(&owner), req.to_json()))
}
