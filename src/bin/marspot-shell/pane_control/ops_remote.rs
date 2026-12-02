//! What the remote clients' process reads: `events.subscribe` (the
//! panes as they change) and `convo.read` / `convo.subscribe` (a pane's
//! conversation).  A subscription answers once, then writes a line per
//! change on the same connection until the caller hangs up; its thread
//! sleeps on the connection's channel, which the main loop's publish,
//! the convo service and the hang-up watch ring.  Nothing polls.
//!
//! Message numbers and epochs go out as decimal strings: they need all
//! 64 bits.

use std::io::Write;
use std::sync::{Arc, Mutex};

use marspot_agent::types::convo::{CallStatus, ConvoMsg, ConvoRole};
use marspot_peer::control::{CONVO_PAGE, ConvoReadArgs, ConvoSubscribeArgs, ErrorCode, Reject};
use marspot_peer::json::{Value, obj};

use super::Reply;
use super::conn::Conn;
use super::dispatch::{Ctx, target};
use crate::agentsvc::convo::{self, View, Why};

/// The ops a connection from the remote clients' process may make.
pub(super) fn remote_may(op: &marspot_peer::control::Op) -> bool {
    use marspot_peer::control::Op;
    matches!(op, Op::List | Op::EventsSubscribe | Op::ConvoRead(_) | Op::ConvoSubscribe(_) | Op::HelperList { .. })
}

fn why(w: Why) -> Reject {
    match w {
        Why::NotBound => Reject::new(ErrorCode::BadRequest, "the pane holds no conversation marspot can read"),
        Why::TooMany => Reject::new(ErrorCode::LimitCount, "too many conversations are being read").retry_after(1_000),
        Why::Io(e) => Reject::new(ErrorCode::Internal, format!("the session record could not be read: {e}")),
    }
}

fn role(r: ConvoRole) -> &'static str {
    match r {
        ConvoRole::User => "user",
        ConvoRole::Assistant => "assistant",
        ConvoRole::ToolCall => "tool_call",
        ConvoRole::ToolResult => "tool_result",
        ConvoRole::Notice => "notice",
    }
}

fn status(s: CallStatus) -> &'static str {
    match s {
        CallStatus::Running => "running",
        CallStatus::Done => "done",
        CallStatus::Failed => "failed",
        CallStatus::Refused => "refused",
    }
}

pub(super) fn msg_json(m: &ConvoMsg) -> Value {
    obj([
        ("seq", m.seq.to_string().into()),
        ("role", role(m.role).into()),
        ("at", (m.at as i64).into()),
        ("text", m.text.as_str().into()),
        ("tool", m.tool.as_str().into()),
        ("call_id", m.call_id.as_str().into()),
        ("status", m.status.map_or(Value::Null, |s| status(s).into())),
        ("truncated", m.truncated.into()),
        ("full_len", (m.full_len as i64).into()),
    ])
}

fn msgs_json(msgs: &[ConvoMsg]) -> Value {
    Value::Arr(msgs.iter().map(msg_json).collect())
}

fn view_json(sid: u64, v: &View) -> Value {
    obj([
        ("pane", (sid as i64).into()),
        ("session", v.session.as_str().into()),
        ("epoch", v.epoch.to_string().into()),
        ("rev", v.rev.to_string().into()),
        ("snapshot", v.snapshot.into()),
        ("older", v.older.into()),
        ("msgs", msgs_json(&v.msgs)),
    ])
}

pub(super) fn convo_read(ctx: &Ctx, a: &ConvoReadArgs) -> Result<Value, Reject> {
    let sid = target(ctx, &a.target)?;
    let limit = a.limit.min(CONVO_PAGE) as usize;
    if let Some(seq) = a.expand {
        let (session, m) = convo::expand(sid, seq).map_err(why)?;
        let m = m.ok_or_else(|| Reject::new(ErrorCode::BadRequest, format!("no message {seq} in the record")))?;
        return Ok(obj([("pane", (sid as i64).into()), ("session", session.into()), ("expanded", true.into()), ("msgs", msgs_json(&[m]))]));
    }
    if let Some(before) = a.before {
        let (session, msgs, older) = convo::before(sid, before, limit).map_err(why)?;
        return Ok(obj([("pane", (sid as i64).into()), ("session", session.into()), ("older", older.into()), ("msgs", msgs_json(&msgs))]));
    }
    Ok(view_json(sid, &convo::newest(sid, limit).map_err(why)?))
}

/// A subscriber that does not read a line for this long is let go.
const WRITE_WITHIN: std::time::Duration = std::time::Duration::from_secs(10);

fn slow_reader_gives_up(conn: &Conn) {
    if let Some(o) = conn.out.as_ref() {
        let _ = o.set_write_timeout(Some(WRITE_WITHIN));
    }
}

/// Write one line; false once the caller is gone.
fn line(conn: &mut Conn, v: Value) -> bool {
    let Some(out) = conn.out.as_mut() else { return false };
    out.write_all(format!("{}\n", v.to_json()).as_bytes()).is_ok()
}

fn ok_line(conn: &mut Conn, v: Value) -> bool {
    let text = marspot_peer::control::Response::Ok(v).to_json();
    conn.out.as_mut().is_some_and(|o| o.write_all(format!("{text}\n").as_bytes()).is_ok())
}

/// Sleep until rung; false when the caller hung up or the shell ends.
/// What came meanwhile is taken with it, and the next change rings
/// again: the caller looks only after this returns.
fn rung(conn: &mut Conn) -> bool {
    loop {
        match conn.rx.recv() {
            Ok(Reply::Rang) => {
                while let Ok(r) = conn.rx.try_recv() {
                    if matches!(r, Reply::HungUp) {
                        return false;
                    }
                }
                conn.rang.store(false, std::sync::atomic::Ordering::Release);
                return true;
            }
            Ok(Reply::HungUp) | Err(_) => return false,
            Ok(_) => {}
        }
    }
}

/// The last line of a conversation subscription whose pane no longer
/// holds a conversation (closed, or its agent left), so the subscriber
/// tells it from the shell going away; None when it may come back.
fn end_line(w: &Why) -> Option<Value> {
    matches!(w, Why::NotBound).then(gone_line)
}

fn gone_line() -> Value {
    obj([("event", "convo".into()), ("gone", true.into())])
}

pub(super) fn convo_subscribe(conn: &mut Conn, ctx: &Ctx, a: &ConvoSubscribeArgs) -> Result<Value, Reject> {
    let sid = target(ctx, &a.target)?;
    let page = CONVO_PAGE as usize;
    let first = match a.cursor {
        Some((e, r)) => convo::since(sid, e, r, page),
        None => convo::newest(sid, page),
    }
    .map_err(why)?;
    let door = Mutex::new(conn.doorbell());
    let bell: convo::Bell = Arc::new(move || door.lock().unwrap_or_else(|p| p.into_inner()).ring());
    let id = convo::subscribe(sid, bell).map_err(why)?;
    conn.streamed = true;
    slow_reader_gives_up(conn);
    let armed = conn.sock.and_then(|fd| super::hangup::watch(fd, conn.tx.clone()));
    let mut at = (first.epoch, first.rev);
    let mut live = ok_line(conn, view_json(sid, &first));
    while live && rung(conn) {
        let v = match convo::since(sid, at.0, at.1, page) {
            Ok(v) => v,
            Err(w) => {
                if let Some(end) = end_line(&w) {
                    line(conn, end);
                }
                break;
            }
        };
        if v.msgs.is_empty() && !v.snapshot {
            // rung with nothing new: the pane may have closed while its
            // binding still stands
            if !(conn.alive)(sid) {
                line(conn, gone_line());
                break;
            }
            continue;
        }
        at = (v.epoch, v.rev);
        let mut ev = view_json(sid, &v);
        ev.set("event", "convo".into());
        live = line(conn, ev);
    }
    drop(armed);
    convo::unsubscribe(sid, id);
    Ok(Value::Null)
}

/// The panes as `pane.list` lists them, each with the session its
/// adapter says it holds.
fn rows(conn: &Conn, ctx: &Ctx) -> Value {
    let now = Ctx { caller: ctx.caller, caller_name: ctx.caller_name.clone(), obs: ctx.view_now(), cfg: Arc::clone(&ctx.cfg), view: ctx.view };
    let mut list = super::ops_read::list(conn, &now);
    let panes: Vec<Value> = list
        .get("panes")
        .map(|p| p.arr().to_vec())
        .unwrap_or_default()
        .into_iter()
        .map(|mut row| {
            let sid = row.get("id").and_then(Value::i64).unwrap_or(0) as u64;
            row.set("session", convo::session_of(sid).map_or(Value::Null, Value::from));
            row
        })
        .collect();
    list.set("panes", Value::Arr(panes));
    list
}

pub(super) fn events(conn: &mut Conn, ctx: &Ctx) -> Result<Value, Reject> {
    let bell = conn.hub.add_bell(conn.doorbell()).ok_or_else(|| Reject::new(ErrorCode::TooManyConnections, "too many subscriptions"))?;
    conn.streamed = true;
    slow_reader_gives_up(conn);
    let armed = conn.sock.and_then(|fd| super::hangup::watch(fd, conn.tx.clone()));
    let mut last = rows(conn, ctx);
    let mut live = ok_line(conn, last.clone());
    while live && rung(conn) {
        let now = rows(conn, ctx);
        if now == last {
            continue;
        }
        let mut ev = now.clone();
        ev.set("event", "panes".into());
        live = line(conn, ev);
        last = now;
    }
    drop(armed);
    conn.hub.remove_bell(bell);
    Ok(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_subscription_ends_with_gone_only_when_the_pane_holds_no_conversation() {
        let end = end_line(&Why::NotBound).expect("a closed pane ends the subscription for good");
        assert_eq!(end.get("gone").and_then(Value::bool), Some(true));
        assert_eq!(end.str_at("event"), Some("convo"));
        assert!(end_line(&Why::TooMany).is_none());
        assert!(end_line(&Why::Io("x".into())).is_none());
    }
}
