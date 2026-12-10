//! The message process's control socket: one JSON request per line,
//! one JSON answer per line.  Whatever connects is another process, so
//! everything read here is checked before it reaches the state.
//!
//! ```text
//! {"op":"hello","pid":N}          the shell's new image, after an exec
//! {"op":"status"}                 pid, parent, open count
//! {"op":"open"}                   the open messages and where each stands
//! {"op":"asked","from":…[,"sending":…]}
//!                                 what pane `from` sent: open, and ended lately;
//!                                 with `sending`, when that send was announced
//! {"op":"submit","from":…,"to":…,"body":…[,"id":…][,"in_reply_to":…][,"expect_reply":false]}
//! {"op":"report","input":"hand_ok",…}   an observation (see `input`)
//! {"op":"stop"[,"keep":true]}     with `keep`, the relays outlive it
//! {"op":"turn","pane":…,"session":…,"event":"seen"|"end"[,"ids":[…]][,"opened":[…]][,"transcript":…][,"text":…][,"name":…,"mode":…,"tell":…]
//!   [,"sending":…,"sending_at":ms][,"failed":true]}
//!                                 a hook's word on its session's turn (`turns`);
//!                                 `failed`: the turn that ended failed;
//!                                 `sending`: the tool call about to send a message
//! {"op":"outbox"}                 take what was left in the outbox now
//! {"op":"idle_notice","sub":…,"to":…,"line":…}
//!                                 send an idle notice to a subscriber, its
//!                                 outcome written to the record
//! ```
//!
//! The inboxes and pane addresses have requests of their own (`side`).

use crate::frame;
use crate::json::{self, Value, obj};

use crate::envelope::Mode;

use super::event::{Ms, valid_id};
use super::letter::Who;
use super::side::{self, SideReq};
use super::step::{Input, Submit};

/// Longest pane address, session or turn id accepted.
const MAX_NAME: usize = 256;
/// Most ids one report may name.
const MAX_IDS: usize = 256;

#[derive(Debug, PartialEq, Eq)]
pub enum Request {
    Hello { pid: i32 },
    Status,
    Open,
    /// `sending`: the tool call whose send the asker wants told apart.
    Asked { from: String, sending: Option<String> },
    Stop,
    /// Stop, leaving the relays to the message process that takes over.
    Handover,
    /// A submit without an id gets a new one.
    Step(Input),
    /// With the tool call about to send a message, and when.
    Turn(super::turns::Report, Option<(String, Ms)>),
    Outbox,
    Side(SideReq),
}

pub fn parse(line: &str) -> Result<Request, String> {
    if line.len() > frame::MAX_LINE * 2 {
        return Err("request too long".into());
    }
    let v = json::parse(line)?;
    Ok(match v.str_at("op").ok_or("no `op`")? {
        "hello" => Request::Hello { pid: v.get("pid").and_then(Value::i64).filter(|p| *p > 0 && *p <= i64::from(i32::MAX)).ok_or("no `pid`")? as i32 },
        "status" => Request::Status,
        "open" => Request::Open,
        "asked" => Request::Asked { from: name(&v, "from")?, sending: v.str_at("sending").map(|_| name(&v, "sending")).transpose()? },
        "stop" if v.get("keep").and_then(Value::bool) == Some(true) => Request::Handover,
        "stop" => Request::Stop,
        "submit" => Request::Step(Input::Submit(submit(&v)?)),
        "report" => Request::Step(report(&v)?),
        "turn" => Request::Turn(turn(&v)?, sending(&v)?),
        "outbox" => Request::Outbox,
        "idle_notice" => Request::Step(idle_notice(&v)?),
        other => Request::Side(side::parse(other, &v)?),
    })
}

fn name(v: &Value, key: &str) -> Result<String, String> {
    let s = v.str_at(key).ok_or_else(|| format!("no `{key}`"))?;
    if s.is_empty() || s.len() > MAX_NAME || s.contains('\n') {
        return Err(format!("`{key}` is not a name"));
    }
    Ok(s.to_string())
}

fn id(v: &Value, key: &str) -> Result<String, String> {
    let s = v.str_at(key).ok_or_else(|| format!("no `{key}`"))?;
    if !valid_id(s) {
        return Err(format!("`{key}` is not an id"));
    }
    Ok(s.to_string())
}

fn opt_id(v: &Value, key: &str) -> Result<Option<String>, String> {
    v.get(key).filter(|x| **x != Value::Null).map(|_| id(v, key)).transpose()
}

fn submit(v: &Value) -> Result<Submit, String> {
    let body = v.str_at("body").ok_or("no `body`")?;
    if body.len() > frame::MAX_LINE {
        return Err("body too long".into());
    }
    Ok(Submit {
        id: opt_id(v, "id")?.unwrap_or_else(crate::rand::uuid_v4),
        from: name(v, "from")?,
        to: name(v, "to")?,
        body: body.to_string(),
        in_reply_to: opt_id(v, "in_reply_to")?,
        expect_reply: v.get("expect_reply").and_then(Value::bool).unwrap_or(true),
        name: v.str_at("name").map(|_| name(v, "name")).transpose()?,
        refuse: None,
    })
}

fn ids(v: &Value) -> Result<Vec<String>, String> {
    ids_at(v, "ids")
}

/// The ids under `key`: none when it is missing.
fn ids_at(v: &Value, key: &str) -> Result<Vec<String>, String> {
    let a = v.get(key).map(Value::arr).unwrap_or_default();
    if a.len() > MAX_IDS {
        return Err(format!("too many {key}"));
    }
    a.iter().map(|x| x.str().filter(|s| valid_id(s)).map(str::to_string).ok_or_else(|| format!("an entry of `{key}` is not an id"))).collect()
}

fn text(v: &Value) -> Result<Option<String>, String> {
    match v.str_at("text") {
        Some(t) if t.len() > frame::MAX_LINE => Err("text too long".into()),
        t => Ok(t.map(str::to_string)),
    }
}

/// Who a turn's relayed answer goes out as: `name`, `mode`, `tell`.
fn who(v: &Value) -> Result<Option<Who>, String> {
    let Some(_) = v.str_at("name") else { return Ok(None) };
    let mode = match v.str_at("mode") {
        Some(m) => Some(Mode::parse(m).ok_or("`mode` is not a class")?),
        None => None,
    };
    Ok(Some(Who { name: name(v, "name")?, mode, tell: v.get("tell").and_then(Value::bool) == Some(true) }))
}

fn turn(v: &Value) -> Result<super::turns::Report, String> {
    let end = match v.str_at("event") {
        Some("seen") => false,
        Some("end") => true,
        _ => return Err("`event` is neither seen nor end".into()),
    };
    let transcript = match v.str_at("transcript") {
        Some(t) if t.starts_with('/') && t.ends_with(".jsonl") && t.len() <= 1024 && !t.contains(['\n', '\0']) => Some(std::path::PathBuf::from(t)),
        Some(_) => return Err("`transcript` is not a transcript".into()),
        None => None,
    };
    // an older hook never says so
    let failed = v.get("failed").and_then(Value::bool) == Some(true);
    Ok(super::turns::Report { pane: name(v, "pane")?, session: name(v, "session")?, end, ids: ids(v)?, opened: ids_at(v, "opened")?, transcript, text: text(v)?, who: who(v)?, failed })
}

/// The send a `turn` report announces: its tool call and the time.
fn sending(v: &Value) -> Result<Option<(String, Ms)>, String> {
    let Some(_) = v.str_at("sending") else { return Ok(None) };
    let at = v.get("sending_at").and_then(Value::i64).filter(|t| *t > 0).ok_or("no `sending_at`")?;
    Ok(Some((name(v, "sending")?, at)))
}

fn report(v: &Value) -> Result<Input, String> {
    Ok(match v.str_at("input").ok_or("no `input`")? {
        "hand_ok" => Input::HandOk { id: id(v, "id")?, session: name(v, "session")? },
        "hand_failed" => Input::HandFailed { id: id(v, "id")?, reason: name(v, "reason")? },
        "lookup" => Input::Lookup {
            id: id(v, "id")?,
            found: v.get("found").and_then(Value::bool).ok_or("no `found`")?,
            session: v.str_at("session").map(|_| name(v, "session")).transpose()?,
        },
        "turn_started" => Input::TurnStarted { pane: name(v, "pane")?, turn: name(v, "turn")?, ids: ids(v)?, opened: ids_at(v, "opened")? },
        "turn_ended" => Input::TurnEnded { pane: name(v, "pane")?, turn: name(v, "turn")?, text: text(v)?, who: who(v)? },
        "thread_read" => Input::ThreadRead {
            pane: name(v, "pane")?,
            turn: name(v, "turn")?,
            ids: ids(v)?,
            opened: ids_at(v, "opened")?,
            ended: v.get("ended").and_then(Value::bool).unwrap_or(false),
            text: text(v)?,
            who: who(v)?,
        },
        "session_changed" => Input::SessionChanged { pane: name(v, "pane")?, session: name(v, "session")? },
        "refused" => Input::Refused { id: id(v, "id")?, reason: name(v, "reason")? },
        "pane_closed" => Input::PaneClosed { pane: name(v, "pane")? },
        "pane_ended" => Input::PaneEnded { pane: name(v, "pane")? },
        "busy" => Input::Busy { pane: name(v, "pane")?, since: v.get("since").and_then(Value::i64) },
        "kick" => Input::Kick,
        other => return Err(format!("unknown input {other:?}")),
    })
}

/// An idle notice to pass on: only a `peer_idle_notice` frame, only
/// to a socket address.
fn idle_notice(v: &Value) -> Result<Input, String> {
    let to = name(v, "to")?;
    if !to.starts_with("uds:/") {
        return Err("`to` is not a socket address".into());
    }
    let line = v.str_at("line").ok_or("no `line`")?;
    match frame::parse_line(line.trim_end()) {
        Ok(frame::Inbound::Control { action, .. }) if action == "peer_idle_notice" && line.len() <= frame::MAX_LINE => {}
        _ => return Err("`line` is not an idle notice".into()),
    }
    Ok(Input::IdleNotice { sub: id(v, "sub")?, to, line: format!("{}\n", line.trim_end()) })
}

pub fn ok(fields: Vec<(&str, Value)>) -> String {
    let mut v = obj([("ok", true.into())]);
    for (k, x) in fields {
        v.set(k, x);
    }
    v.to_json()
}

pub fn err(e: &str) -> String {
    obj([("ok", false.into()), ("error", e.into())]).to_json()
}
