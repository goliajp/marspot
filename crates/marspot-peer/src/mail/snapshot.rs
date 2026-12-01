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

const NAME: &str = "open.snapshot";

pub(super) fn save(dir: &Path, mail: &Mail, day: &str, pos: u64) -> io::Result<()> {
    let open: Vec<Value> = mail.open.values().map(to_json).collect();
    let v = obj([("v", VERSION.into()), ("day", day.into()), ("pos", (pos as i64).into()), ("open", Value::Arr(open))]);
    let tmp = dir.join(format!(".{NAME}.tmp"));
    std::fs::write(&tmp, v.to_json())?;
    std::fs::rename(&tmp, dir.join(NAME))
}

/// The open messages and where to go on replaying from, when the
/// snapshot can be used with the record files `days`.
pub(super) fn load(dir: &Path, days: &[String]) -> Option<(BTreeMap<String, Msg>, String, u64)> {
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
    Some((open, day, pos as u64))
}

fn phase_name(p: Phase) -> &'static str {
    match p {
        Phase::Accepted => "accepted",
        Phase::Handed => "handed",
        Phase::Started => "started",
        Phase::Answered => "answered",
        Phase::HandedBack => "handed_back",
        Phase::Read => "read",
        Phase::Lapsed => "lapsed",
        Phase::Failed => "failed",
    }
}

fn phase(s: &str) -> Option<Phase> {
    [
        Phase::Accepted,
        Phase::Handed,
        Phase::Started,
        Phase::Answered,
        Phase::HandedBack,
        Phase::Read,
        Phase::Lapsed,
        Phase::Failed,
    ]
    .into_iter()
    .find(|p| phase_name(*p) == s)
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
        ("phase", phase_name(m.phase).into()),
        ("pending_since", m.pending_since.into()),
        ("attempt_open", m.attempt_open.into()),
        ("failures", i64::from(m.failures).into()),
        ("retry_at", opt_ms(m.retry_at)),
        ("session", opt_str(&m.session)),
        ("handed_at", opt_ms(m.handed_at)),
        ("turn", opt_str(&m.turn)),
    ]);
    v.set("answer", m.answer.as_ref().map_or(Value::Null, |(a, _)| a.as_str().into()));
    v.set("how", m.answer.as_ref().map_or(Value::Null, |(_, h)| h.name().into()));
    v.set("answered_at", opt_ms(m.answered_at));
    v.set("note", opt_str(&m.note));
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
        accepted_at: t("accepted_at")?,
        phase: phase(v.str_at("phase")?)?,
        pending_since: t("pending_since")?,
        attempt_open: v.get("attempt_open")?.bool()?,
        failures: t("failures")?.clamp(0, i64::from(u32::MAX)) as u32,
        retry_at: t("retry_at"),
        session: s("session"),
        handed_at: t("handed_at"),
        turn: s("turn"),
        answer,
        answered_at: t("answered_at"),
        note: s("note"),
    })
}
