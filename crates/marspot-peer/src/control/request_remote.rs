//! The read-only requests a remote client's process makes: the panes'
//! changes as they happen, and a pane's conversation.  Message numbers
//! and epochs are written as decimal strings: they need all 64 bits.

use super::{Args, bad};
use crate::control::Reject;
use crate::json::Value;

/// Messages in one page.
pub const CONVO_PAGE: u32 = 50;

#[derive(Clone, Debug, PartialEq)]
pub struct ConvoReadArgs {
    pub target: String,
    /// The page before this message; none for the newest page.
    pub before: Option<u64>,
    pub limit: u32,
    /// This one message in full, in place of a page.
    pub expand: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConvoSubscribeArgs {
    pub target: String,
    /// `(epoch, rev)` already seen; none, or one no longer held, starts
    /// with the newest page.
    pub cursor: Option<(u64, u64)>,
}

/// A 64-bit number given as a decimal string or a whole number.
fn big(a: &Args, k: &str) -> Result<Option<u64>, Reject> {
    match a.0.get(k) {
        Some(Value::Str(s)) => s.parse().map(Some).map_err(|_| bad(format!("`{k}` must be a decimal number"))),
        _ => a.uint(k),
    }
}

pub(super) fn read(a: &Args) -> Result<ConvoReadArgs, Reject> {
    let limit = a.uint("limit")?.map_or(CONVO_PAGE, |n| n.clamp(1, u64::from(CONVO_PAGE)) as u32);
    Ok(ConvoReadArgs { target: a.target()?, before: big(a, "before")?, limit, expand: big(a, "expand")? })
}

pub(super) fn subscribe(a: &Args) -> Result<ConvoSubscribeArgs, Reject> {
    let cursor = match (big(a, "epoch")?, big(a, "rev")?) {
        (Some(e), Some(r)) => Some((e, r)),
        (None, None) => None,
        _ => return Err(bad("`epoch` and `rev` go together")),
    };
    Ok(ConvoSubscribeArgs { target: a.target()?, cursor })
}

pub(super) fn read_json(r: &ConvoReadArgs) -> Vec<(String, Value)> {
    let mut kv = vec![("target".to_string(), r.target.as_str().into()), ("limit".into(), i64::from(r.limit).into())];
    if let Some(b) = r.before {
        kv.push(("before".into(), b.to_string().into()));
    }
    if let Some(e) = r.expand {
        kv.push(("expand".into(), e.to_string().into()));
    }
    kv
}

pub(super) fn subscribe_json(s: &ConvoSubscribeArgs) -> Vec<(String, Value)> {
    let mut kv = vec![("target".to_string(), s.target.as_str().into())];
    if let Some((e, r)) = s.cursor {
        kv.push(("epoch".into(), e.to_string().into()));
        kv.push(("rev".into(), r.to_string().into()));
    }
    kv
}

#[cfg(test)]
mod tests {
    use crate::control::request::{Op, Request, parse};

    #[test]
    fn remote_requests_round_trip_with_full_width_numbers() {
        let line = r#"{"op":"convo.read","args":{"target":"7","before":"18446744073709551615","limit":500}}"#;
        let Op::ConvoRead(r) = parse(line).unwrap().op else { panic!("not a convo.read") };
        assert_eq!((r.before, r.limit, r.expand), (Some(u64::MAX), 50, None));
        let again = parse(&Request { op: Op::ConvoRead(r.clone()), caller_thread: None }.to_json()).unwrap();
        assert_eq!(again.op, Op::ConvoRead(r));

        let line = r#"{"op":"convo.subscribe","args":{"target":"7","epoch":"5","rev":9}}"#;
        let Op::ConvoSubscribe(s) = parse(line).unwrap().op else { panic!("not a convo.subscribe") };
        assert_eq!(s.cursor, Some((5, 9)));
        let again = parse(&Request { op: Op::ConvoSubscribe(s.clone()), caller_thread: None }.to_json()).unwrap();
        assert_eq!(again.op, Op::ConvoSubscribe(s));
        assert!(parse(r#"{"op":"convo.subscribe","args":{"target":"7","epoch":"5"}}"#).is_err());
        assert_eq!(parse(r#"{"op":"events.subscribe"}"#).unwrap().op, Op::EventsSubscribe);
    }
}
