//! What the shell asks of the message process beside its record: the
//! inboxes it keeps (one relay per agent session) and the pane
//! addresses it listens on.  Every call is one line out and one line
//! back on its control socket; None means no message process answered.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use marspot_peer::json::{self, Value, obj};
use marspot_proc::ProcId;

/// How long a request gets for its answer.
pub(super) const ANSWER: Duration = Duration::from_secs(2);
/// Starting a relay waits for its sockets.
const OPEN_ANSWER: Duration = Duration::from_secs(10);

/// Bumped each time this shell starts or takes over a message process:
/// a new one has to be told the panes again.
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub(super) fn bump() {
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

pub(super) fn generation() -> u64 {
    GENERATION.load(Ordering::Acquire)
}

/// Ask on the control socket in `dir`; the answer's line, parsed.
pub(super) fn ask(dir: &Path, req: &str, wait: Duration) -> Option<Value> {
    ask_or(dir, req, wait).ok()
}

/// Why a request got no answer.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum NoAnswer {
    /// Nothing listens: there is no message process.
    Absent,
    /// One took the request and did not answer in time, or not sensibly.
    Silent(String),
}

/// [`ask`], telling a missing message process from a silent one.
pub(super) fn ask_or(dir: &Path, req: &str, wait: Duration) -> Result<Value, NoAnswer> {
    let mut s = marspot_term::uds_path::connect(marspot_peer::mail::run::ctl_path(dir)).map_err(|_| NoAnswer::Absent)?;
    let silent = |e: String| NoAnswer::Silent(e);
    s.set_read_timeout(Some(wait)).map_err(|e| silent(e.to_string()))?;
    s.set_write_timeout(Some(wait)).map_err(|e| silent(e.to_string()))?;
    s.write_all(req.as_bytes()).and_then(|()| s.write_all(b"\n")).map_err(|e| silent(e.to_string()))?;
    let mut line = String::new();
    BufReader::new(&s).read_line(&mut line).map_err(|e| silent(e.to_string()))?;
    json::parse(&line).map_err(|e| silent(format!("no answer: {e}")))
}

fn answer(v: Value) -> Result<Value, String> {
    match v.get("ok").and_then(Value::bool) {
        Some(true) => Ok(v),
        _ => Err(v.str_at("error").unwrap_or("the message process refused").to_string()),
    }
}

/// An inbox the message process keeps.
pub(super) struct Opened {
    pub id: String,
    pub public: String,
    pub send: String,
    pub relay_pid: i32,
    /// Kept from an earlier image of this shell.
    pub adopted: bool,
}

/// The inbox for `agent`'s session `tag`, in `public_dir`, passing what
/// arrives to `upstream`, which answers each frame.  None only when no
/// message process listens: one that took the request and did not
/// answer in time may still open the inbox, and a later open takes that
/// one back rather than starting a relay of the shell's own beside it.
pub(super) fn open_relay(dir: &Path, agent: ProcId, tag: &str, public_dir: &Path, upstream: &Path) -> Option<Result<Opened, String>> {
    let req = obj([
        ("op", "relay_open".into()),
        ("agent_pid", i64::from(agent.pid).into()),
        ("agent_start", (agent.start_us as i64).into()),
        ("tag", tag.into()),
        ("public_dir", public_dir.to_string_lossy().as_ref().into()),
        ("upstream", upstream.to_string_lossy().as_ref().into()),
        ("acks", true.into()),
    ]);
    let v = match ask_or(dir, &req.to_json(), OPEN_ANSWER) {
        Ok(v) => v,
        Err(NoAnswer::Absent) => return None,
        Err(NoAnswer::Silent(e)) => return Some(Err(format!("the message process did not answer: {e}"))),
    };
    Some(answer(v).and_then(|v| {
        let s = |k: &str| v.str_at(k).map(str::to_string).ok_or_else(|| format!("no `{k}` in the answer"));
        Ok(Opened {
            id: s("id")?,
            public: s("public")?,
            send: s("send")?,
            relay_pid: v.get("relay_pid").and_then(Value::i64).and_then(|p| i32::try_from(p).ok()).ok_or("no `relay_pid`")?,
            adopted: v.get("adopted").and_then(Value::bool) == Some(true),
        })
    }))
}

pub(super) fn close_relay(dir: &Path, id: &str) -> Result<(), String> {
    let v = ask(dir, &obj([("op", "relay_close".into()), ("id", id.into())]).to_json(), OPEN_ANSWER).ok_or("no message process")?;
    answer(v).map(drop)
}

/// The relays the message process keeps: `(id, relay pid)`.
pub(super) fn relays(dir: &Path) -> Vec<(String, i32)> {
    let Some(v) = ask(dir, r#"{"op":"relays"}"#, ANSWER).and_then(|v| answer(v).ok()) else { return Vec::new() };
    v.get("relays")
        .map_or(&[][..], Value::arr)
        .iter()
        .filter_map(|r| Some((r.str_at("id")?.to_string(), i32::try_from(r.get("relay_pid")?.i64()?).ok()?)))
        .collect()
}

/// The panes of `owner` that are open, and whether their hooks report
/// no turns (`peer_age`); false when not told.
pub(super) fn tell_panes(dir: &Path, owner: &str, open: &[u16], silent_hooks: bool) -> bool {
    let codes = Value::Arr(open.iter().map(|c| i64::from(*c).into()).collect());
    let req = obj([("op", "panes".into()), ("owner", owner.into()), ("open", codes), ("silent_hooks", silent_hooks.into())]);
    ask(dir, &req.to_json(), ANSWER).is_some_and(|v| answer(v).is_ok())
}
