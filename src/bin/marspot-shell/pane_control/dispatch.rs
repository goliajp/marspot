//! One request, start to answer: read it, see who asks, apply the
//! switches and the rates, run the op, write down what was refused.

use std::sync::Arc;
use std::time::Duration;

use marspot_peer::control::{ErrorCode, Op, Reject, Response, request};
use marspot_peer::json::Value;

use super::super::observe::{self, Observation};
use super::audit::Rec;
use super::caller::{self, CallerKey};
use super::config::Config;
use super::conn::Conn;
use super::limits::Kind;
use super::{names, ops_input, ops_pane, ops_read};

/// What every op is handed besides its arguments.
pub(super) struct Ctx {
    pub caller: CallerKey,
    /// The caller's full pane name, or `external`.
    pub caller_name: String,
    pub obs: Arc<Observation>,
    pub cfg: Arc<Config>,
    /// Where a view as recent as asked comes from.
    pub view: fn(&Ctx, Want) -> Arc<Observation>,
}

/// A view at most `age` old, waited for at most `wait` (`None`: until it
/// comes); past the wait, the latest there is.
#[derive(Clone, Copy)]
pub(super) struct Want {
    pub age: Duration,
    pub wait: Option<Duration>,
}

/// How long an open waits for a view taken after it.  Normally that is
/// the walk under way plus one more, well under a second; five seconds,
/// two and a half of the observer's intervals, means the walk is stuck
/// rather than slow, and the open answers without it.
pub(super) const FROM_NOW_WAIT: Duration = Duration::from_secs(5);

impl Ctx {
    /// A view at most the observer's interval old, for a request that
    /// waited after `obs` was taken.
    pub fn view_now(&self) -> Arc<Observation> {
        (self.view)(self, Want { age: observe::INTERVAL, wait: None })
    }

    /// A view taken after this call, published for every request that
    /// comes after it; after [`FROM_NOW_WAIT`], the latest there is.
    pub fn view_from_now(&self) -> Arc<Observation> {
        (self.view)(self, Want { age: Duration::ZERO, wait: Some(FROM_NOW_WAIT) })
    }
}

/// How recently a key in the focused pane counts as the user typing.
const TYPING_MS: u64 = 1_000;

pub(super) fn handle(conn: &mut Conn, line: &str) -> Response {
    let req = match request::parse(line) {
        Ok(r) => r,
        Err(r) => return refuse(conn, "external", "bad_request", "?", "", r),
    };
    // one walk of the process table per interval, however many requests
    let obs = observe::shared().fresh(observe::INTERVAL);
    let caller = caller::identify(&conn.peer, req.caller_thread.as_deref(), caller::codex_threads);
    let caller_name = match caller {
        CallerKey::Pane(sid) => names::full_name(sid, &obs),
        CallerKey::External => "external".into(),
    };
    // walks are shared per interval, so a later view costs at most one more
    let ctx = Ctx { caller, caller_name, obs, cfg: conn.hub.config(), view: |_, w| observe::shared().fresh_within(w.age, w.wait) };
    let op_name: &'static str = static_name(&req.op);
    match run(conn, &ctx, &req.op) {
        Ok(v) => Response::Ok(v),
        Err(r) => {
            let pane = target_of(&req.op).unwrap_or("");
            refuse(conn, &ctx.caller_name, r.code.as_str(), op_name, pane, r)
        }
    }
}

fn refuse(conn: &Conn, caller: &str, code: &'static str, op: &'static str, pane: &str, r: Reject) -> Response {
    conn.hub.audit.refused(caller.to_string(), code, op, pane.to_string());
    Response::Err(r)
}

pub(super) fn run(conn: &mut Conn, ctx: &Ctx, op: &Op) -> Result<Value, Reject> {
    if !ctx.cfg.enabled {
        return Err(Reject::new(ErrorCode::Disabled, "pane control is switched off (control_enabled in settings.toml)"));
    }
    // the claimed thread's pane and the one the process descends from:
    // naming another pane's thread must not get a denied pane through
    let panes = [ctx.caller.sid(), conn.peer.pane];
    for sid in panes.iter().enumerate().filter_map(|(i, p)| p.filter(|s| !panes[..i].contains(&Some(*s)))) {
        if let Some(cwd) = names::cwd_of(sid, &ctx.obs)
            && conn.hub.deny.lock().unwrap_or_else(|p| p.into_inner()).denies(&cwd)
        {
            return Err(Reject::new(ErrorCode::Disabled, format!("panes in {cwd} may not control panes (control-deny.tsv)")));
        }
    }
    if conn.peer.pid.is_some_and(crate::platform::remote::is_remote) && !super::ops_remote::remote_may(op) {
        return Err(Reject::new(ErrorCode::Disabled, format!("the remote clients' process may not make {}", op.name())));
    }
    let kind = match op {
        Op::Send(_) | Op::Run(_) => Kind::Input,
        Op::Read(_) | Op::List | Op::Audit { .. } | Op::HelperList { .. } | Op::EventsSubscribe | Op::ConvoRead(_) | Op::ConvoSubscribe(_) => Kind::Read,
        Op::Open(_) => Kind::Spawn,
        _ => Kind::Other,
    };
    let now = conn.hub.now_ms();
    conn.hub.limits.lock().unwrap_or_else(|p| p.into_inner()).admit(&ctx.cfg, ctx.caller, kind, now)?;
    match op {
        Op::List => Ok(ops_read::list(conn, ctx)),
        Op::Read(a) => ops_read::read(conn, ctx, a),
        Op::Audit { limit } => Ok(ops_read::audit(conn, *limit)),
        Op::Send(a) => ops_input::send(conn, ctx, a),
        Op::Run(a) => ops_input::run(conn, ctx, a),
        Op::Open(a) => ops_pane::open(conn, ctx, a),
        Op::Close { target } => ops_pane::close(conn, ctx, target),
        Op::Name { target, name } => super::ops_name::set(conn, ctx, target, name.as_deref()),
        Op::Keep(a) => super::ops_keep::keep(conn, ctx, a),
        Op::Resize { target, cols, rows } => ops_pane::resize(conn, ctx, target, *cols, *rows),
        Op::Place { target, place, force } => ops_pane::place(conn, ctx, target, *place, *force),
        Op::Parent { target, parent } => super::ops_parent::set(conn, ctx, target, parent.as_deref()),
        Op::HelperStart(_) | Op::HelperList { .. } | Op::HelperStop(_) | Op::HelperExtend(_) => super::helpers_port::serve(conn, ctx, op),
        Op::ProcStop(a) => super::ops_proc::stop(conn, ctx, a),
        Op::ResetClaim(a) => Ok(crate::agentsvc::accounts::reset::from_socket(a)),
        Op::ResetStatus => Ok(crate::agentsvc::accounts::reset::status()),
        Op::AccountPick(a) => crate::plugins::usage::for_runs::pick(a),
        Op::AccountDone { run } => crate::plugins::usage::for_runs::done(*run),
        Op::EventsSubscribe => super::ops_remote::events(conn, ctx),
        Op::ConvoRead(a) => super::ops_remote::convo_read(ctx, a),
        Op::ConvoSubscribe(a) => super::ops_remote::convo_subscribe(conn, ctx, a),
    }
}

fn static_name(op: &Op) -> &'static str {
    match op {
        Op::EventsSubscribe | Op::ConvoRead(_) | Op::ConvoSubscribe(_) | Op::HelperExtend(_) => op.name(),
        Op::List => "pane.list",
        Op::Open(_) => "pane.open",
        Op::Send(_) => "pane.send",
        Op::Run(_) => "pane.run",
        Op::Read(_) => "pane.read",
        Op::Resize { .. } => "pane.resize",
        Op::Place { .. } => "pane.place",
        Op::Parent { .. } => "pane.parent",
        Op::Close { .. } => "pane.close",
        Op::Name { .. } => "pane.name",
        Op::Keep(_) => "pane.keep",
        Op::Audit { .. } => "pane.audit",
        Op::HelperStart(_) => "helper.start",
        Op::HelperList { .. } => "helper.list",
        Op::HelperStop(_) => "helper.stop",
        Op::ProcStop(_) => "proc.stop",
        Op::ResetClaim(_) => "reset.claim",
        Op::ResetStatus => "reset.status",
        Op::AccountPick(_) => "account.pick",
        Op::AccountDone { .. } => "account.done",
    }
}

fn target_of(op: &Op) -> Option<&str> {
    match op {
        Op::Send(a) => Some(&a.target),
        Op::Run(a) => Some(&a.target),
        Op::Read(a) => Some(&a.target),
        Op::ConvoRead(a) => Some(&a.target),
        Op::ConvoSubscribe(a) => Some(&a.target),
        Op::Keep(a) => Some(&a.target),
        Op::Resize { target, .. } | Op::Place { target, .. } | Op::Parent { target, .. } | Op::Close { target } | Op::Name { target, .. } => Some(target),
        _ => None,
    }
}

/// The session `target` names, alive now.  `self` is the caller's pane.
/// A session id the observation is too old to list still counts when
/// the registry has it and its process runs: a pane opened a moment ago.
pub(super) fn target(ctx: &Ctx, t: &str) -> Result<u64, Reject> {
    let sid = if t.trim() == "self" {
        ctx.caller.sid().ok_or_else(|| Reject::new(ErrorCode::NoSuchPane, "`self`: the caller is not in a pane"))?
    } else {
        let found = names::resolve_coded(t, &ctx.obs);
        match (found, names::parse_target(t)) {
            (Err(r), Ok(names::Target::Id(sid))) if r.code == ErrorCode::NoSuchPane && alive(sid) => sid,
            (found, Ok(names::Target::Name(n))) => with_unlisted(&n, ctx, found)?,
            (found, _) => found?,
        }
    };
    if !alive(sid) {
        return Err(Reject::new(ErrorCode::NoSuchPane, format!("pane {sid} has ended")));
    }
    Ok(sid)
}

/// What a name found, with the live panes named `n` of their own that
/// the observation is too old to list: a name of several panes, listed or
/// not, is ambiguous.
fn with_unlisted(n: &str, ctx: &Ctx, found: Result<u64, Reject>) -> Result<u64, Reject> {
    let late = names::named_unlisted(n, |s| ctx.obs.session(s).is_some(), alive);
    let all: Vec<u64> = match (found, &late[..]) {
        (found, []) => return found,
        (Ok(sid), _) => std::iter::once(sid).chain(late).collect(),
        (Err(r), [sid]) if r.code == ErrorCode::NoSuchPane => return Ok(*sid),
        (Err(r), _) if r.code == ErrorCode::NoSuchPane => late,
        (Err(r), _) => return Err(r),
    };
    let mut r = Reject::new(ErrorCode::AmbiguousPane, format!("{} panes are named {n:?}; say which by name#code", all.len()));
    r.candidates = all.iter().map(|s| names::full_name_or_entry(*s, &ctx.obs)).collect();
    Err(r)
}

/// Whether pane `sid` still runs: the registry has it and its process
/// is alive.  The one judgement of a pane's end for its conversation
/// subscriptions, here and in the convo service's sweep.
pub(crate) fn alive(sid: u64) -> bool {
    marspot_term::session_registry::read_session_entry(sid).is_ok_and(|e| e.pid > 1 && marspot_proc::pid_is_alive(e.pid))
}

/// The user typed into `sid` in the last second while it had the focus.
pub(super) fn user_typing(conn: &Conn, sid: u64) -> bool {
    typed_into(conn) == Some(sid)
}

/// The pane the user typed into in the last second.
pub(super) fn typed_into(conn: &Conn) -> Option<u64> {
    use std::sync::atomic::Ordering;
    let h = conn.hub;
    let last = h.last_key_ms.load(Ordering::Relaxed);
    (last > 0 && h.now_ms().saturating_sub(last) < TYPING_MS).then(|| h.focus.load(Ordering::Relaxed))
}

pub(super) fn view_typing_reject() -> Reject {
    Reject::new(ErrorCode::UserTyping, "the user is typing where it is shown; pass force to change what is shown anyway")
}

pub(super) fn typing_reject() -> Reject {
    Reject::new(ErrorCode::UserTyping, "the user is typing in that pane; pass force to send anyway")
}

/// Write down a request that changed something.
pub(super) fn audit(conn: &Conn, ctx: &Ctx, op: &'static str, sid: u64, content: Option<Vec<u8>>, echo_off: bool, result: &str) {
    let reached = matches!(result, "written" | "ended" | "timeout") || result.starts_with("exit ");
    if matches!(op, "pane.send" | "pane.run") && reached {
        super::helpers_port::input_seen(sid);
        conn.hub.input_sent(sid);
    }
    conn.hub.audit.record(Rec {
        at_ms: super::audit_log::now_ms(),
        caller: ctx.caller_name.clone(),
        pid: conn.peer.pid,
        exe: conn.peer.exe.clone(),
        op,
        pane: names::full_name(sid, &ctx.obs),
        sid,
        content,
        echo_off,
        result: result.to_string(),
    });
}
