//! `open.snapshot`: the open messages and the place in the record they
//! were taken at, so a start replays only what came after.  It is a
//! cache of the record: unreadable, from another version, or pointing
//! at a file no longer there, it is ignored and the record replayed
//! whole.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use crate::json::{self, Value, obj};

use super::event::{How, Kind, MIN_COMPAT, VERSION};
use super::machine::{Mail, Msg, Phase};
use super::reply::Replying;

const NAME: &str = "open.snapshot";

pub(super) fn save(dir: &Path, mail: &Mail, day: &str, pos: u64) -> io::Result<()> {
    let open: Vec<Value> = mail.open.values().map(to_json).collect();
    let replying = mail.replying.iter().map(|((a, b), r)| Value::Arr(vec![a.as_str().into(), b.as_str().into(), r.turn.as_str().into(), r.msg.as_str().into(), r.at.into()]));
    let mut v = obj([("v", VERSION.into()), ("day", day.into()), ("pos", (pos as i64).into()), ("open", Value::Arr(open))]);
    v.set("replying", Value::Arr(replying.collect()));
    let tmp = dir.join(format!(".{NAME}.tmp"));
    std::fs::write(&tmp, v.to_json())?;
    std::fs::rename(&tmp, dir.join(NAME))
}

/// What a snapshot holds of the state.
pub(super) struct Taken {
    pub open: BTreeMap<String, Msg>,
    pub replying: BTreeMap<(String, String), Replying>,
}

/// The state kept and where to go on replaying from, when the snapshot
/// can be used with the record files `days`.  One written before panes
/// were kept as replying has none.
pub(super) fn load(dir: &Path, days: &[String]) -> Option<(Taken, String, u64)> {
    let text = std::fs::read_to_string(dir.join(NAME)).ok()?;
    let v = json::parse(&text).ok()?;
    if !(MIN_COMPAT..=VERSION).contains(&v.get("v")?.i64()?) {
        return None;
    }
    let day = v.str_at("day")?.to_string();
    let pos = v.get("pos")?.i64()?;
    let len = std::fs::metadata(dir.join(format!("{day}.log"))).ok()?.len();
    if !days.contains(&day) || pos < 0 || pos as u64 > len {
        return None;
    }
    let mut open = BTreeMap::new();
    for m in v.get("open")?.arr() {
        let m = from_json(m)?;
        open.insert(m.id.clone(), m);
    }
    let mut replying = BTreeMap::new();
    for r in v.get("replying").map_or(&[][..], Value::arr) {
        let s = |i: usize| r.arr().get(i).and_then(Value::str).map(str::to_string);
        let (Some(a), Some(b), Some(turn), Some(msg), Some(at)) = (s(0), s(1), s(2), s(3), r.arr().get(4).and_then(Value::i64)) else { return None };
        replying.insert((a, b), Replying { turn, msg, at });
    }
    Some((Taken { open, replying }, day, pos as u64))
}

fn opt_str(s: &Option<String>) -> Value {
    s.as_deref().map_or(Value::Null, Value::from)
}

fn opt_ms(t: Option<i64>) -> Value {
    t.map_or(Value::Null, Value::from)
}

fn to_json(m: &Msg) -> Value {
    let mut v = obj([
        ("id", m.id.as_str().into()),
        ("kind", m.kind.name().into()),
        ("from", m.from.as_str().into()),
        ("to", m.to.as_str().into()),
        ("in_reply_to", opt_str(&m.in_reply_to)),
        ("expect_reply", m.expect_reply.into()),
        ("len", (m.len as i64).into()),
        ("accepted_at", m.accepted_at.into()),
        ("phase", m.phase.name().into()),
        ("pending_since", m.pending_since.into()),
        ("attempt_open", m.attempt_open.into()),
        ("failures", i64::from(m.failures).into()),
        ("retry_at", opt_ms(m.retry_at)),
        ("session", opt_str(&m.session)),
        ("handed_at", opt_ms(m.handed_at)),
        ("turn", opt_str(&m.turn)),
    ]);
    v.set("started_at", opt_ms(m.started_at));
    if let Some(o) = m.opened {
        v.set("opened", o.into());
    }
    if m.relay {
        v.set("relay", true.into());
    }
    if m.shell_relay {
        v.set("shell_relay", true.into());
    }
    v.set("answer", m.answer.as_ref().map_or(Value::Null, |(a, _)| a.as_str().into()));
    v.set("how", m.answer.as_ref().map_or(Value::Null, |(_, h)| h.name().into()));
    v.set("answered_at", opt_ms(m.answered_at));
    v.set("note", opt_str(&m.note));
    if m.tell {
        v.set("tell", true.into());
    }
    v.set("attempt_at", opt_ms(m.attempt_at));
    if let Some(t) = m.held_until {
        v.set("held_until", t.into());
    }
    v
}

fn from_json(v: &Value) -> Option<Msg> {
    let s = |k: &str| v.str_at(k).map(str::to_string);
    let t = |k: &str| v.get(k).and_then(Value::i64);
    let answer = match (s("answer"), v.str_at("how").and_then(How::parse)) {
        (Some(a), Some(h)) => Some((a, h)),
        _ => None,
    };
    Some(Msg {
        id: s("id")?,
        kind: Kind::parse(v.str_at("kind")?)?,
        from: s("from")?,
        to: s("to")?,
        in_reply_to: s("in_reply_to"),
        expect_reply: v.get("expect_reply")?.bool()?,
        len: t("len")?.max(0) as u64,
        relay: v.get("relay").and_then(Value::bool) == Some(true),
        shell_relay: v.get("shell_relay").and_then(Value::bool) == Some(true),
        accepted_at: t("accepted_at")?,
        phase: Phase::parse(v.str_at("phase")?)?,
        pending_since: t("pending_since")?,
        attempt_open: v.get("attempt_open")?.bool()?,
        failures: t("failures")?.clamp(0, i64::from(u32::MAX)) as u32,
        retry_at: t("retry_at"),
        session: s("session"),
        handed_at: t("handed_at"),
        turn: s("turn"),
        started_at: t("started_at"),
        opened: v.get("opened").and_then(Value::bool),
        answer,
        answered_at: t("answered_at"),
        tell: v.get("tell").and_then(Value::bool) == Some(true),
        attempt_at: t("attempt_at"),
        note: s("note"),
        held_until: t("held_until"),
    })
}
