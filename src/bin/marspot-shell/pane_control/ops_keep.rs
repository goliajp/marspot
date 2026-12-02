//! `pane.keep`: put a pane in `kept-panes.tsv`, or take it out, and
//! open a kept pane again from one of the shell's own threads.

use std::sync::atomic::{AtomicU64, Ordering};

use marspot_peer::control::{ErrorCode, KeepArgs, OpenArgs, Reject};
use marspot_peer::json::{Value, obj};
use marspot_term::kept_panes::{self, Kept};

use super::caller::{CallerKey, Peer};
use super::conn::Conn;
use super::dispatch::{Ctx, audit, target};
use super::{hub, names, ops_pane};
use crate::observe;
use crate::plugins::kept::trust;

#[path = "ops_flags.rs"]
pub(super) mod flags;

#[path = "ops_keep_row.rs"]
mod row;

/// Changes to the kept panes made over the socket in this process.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// The kept panes changed here: whatever acts on them looks again now,
/// not on a clock that may be at rest.
fn changed() {
    CHANGES.fetch_add(1, Ordering::Relaxed);
    crate::pump::knock();
}

/// How many changes to the kept panes were made over the socket in this
/// process; a new count is a reason to read them again.
pub(crate) fn changes() -> u64 {
    CHANGES.load(Ordering::Relaxed)
}

fn internal(e: std::io::Error) -> Reject {
    Reject::new(ErrorCode::Internal, format!("kept-panes.tsv: {e}"))
}

/// The agent running in pane `sid`, as the agent table has it.
fn agent_in(sid: u64) -> Option<String> {
    let code = marspot_term::pane_code::code_for(sid).ok()?;
    let table = marspot_peer::panes::live(&marspot_peer::peers::live_entries());
    table.iter().find(|p| p.code == Some(code)).and_then(|p| p.agent.clone())
}

pub(super) fn keep(conn: &mut Conn, ctx: &Ctx, a: &KeepArgs) -> Result<Value, Reject> {
    if a.off {
        return off(conn, ctx, &a.target);
    }
    let sid = target(ctx, &a.target)?;
    let old = kept_panes::read().into_iter().find(|r| r.sid == Some(sid));
    let agent = a.agent.map(|k| k.as_str().to_string()).or_else(|| agent_in(sid)).or_else(|| old.as_ref().map(|k| k.agent.clone()));
    let agent = agent.ok_or_else(|| Reject::new(ErrorCode::BadRequest, "no agent runs in that pane: say which with `agent`"))?;
    if let Some(Some(n)) = a.profile
        && !agent_kind(&agent).is_some_and(|k| crate::plugins::handoff::profiles(k).iter().any(|(p, _)| *p == n))
    {
        return Err(Reject::new(ErrorCode::NoAccount, format!("{agent} has no account P{n} on this machine")));
    }
    let cwd = names::cwd_of(sid, &ctx.obs).or_else(|| names::cwd_of_entry(sid)).ok_or_else(|| Reject::new(ErrorCode::NoSuchPane, "the pane's directory is not known"))?;
    let parent = ctx.obs.session(sid).map(|s| s.entry.shadow_of).or_else(|| marspot_term::session_registry::read_session_entry(sid).ok().map(|e| e.shadow_of));
    let now = row::Now {
        sid,
        name: marspot_term::pane_names::name_of(sid),
        cwd,
        code: marspot_term::pane_code::code_for(sid).ok(),
        shadow: !super::panes::in_window(sid),
        parent: parent.filter(|p| *p != 0),
        caller: ctx.caller.sid(),
    };
    let row = row::merged(old.as_ref(), now, agent, a);
    kept_panes::check(&row).map_err(|e| Reject::new(ErrorCode::BadRequest, e))?;
    let kind = agent_kind(&row.agent).ok_or_else(|| Reject::new(ErrorCode::BadRequest, "the agent is one of claude, codex, gemini, kimi"))?;
    let given = a.flags.as_deref().map(|f| flags::checked(kind, f)).transpose()?;
    let out = kept_panes::keep(row.clone()).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => Reject::new(ErrorCode::BadRequest, e.to_string()),
        std::io::ErrorKind::QuotaExceeded => Reject::new(ErrorCode::LimitCount, e.to_string()),
        _ => internal(e),
    });
    audit(conn, ctx, "pane.keep", sid, Some(row.agent.as_bytes().to_vec()), false, out.as_ref().map_or_else(|r| r.code.as_str(), |_| "kept"));
    out?;
    if let Some(words) = &given {
        crate::plugins::handoff::launch_flags::give(sid, kind, words.clone());
    }
    changed();
    if row.extra.trust_dir && kind == crate::plugins::handoff::Agent::Claude {
        // a claude kept while it waits at the dialog gets it answered now
        let w = trust::Watch { sid, dir: row.cwd.clone().into(), allow: true, starter: row.extra.starter, by: trust::By::Keeper };
        trust::watch(w);
    }
    let mut v = answer(sid, &row, &names::full_name_or_entry(sid, &ctx.obs), true);
    v.set("trust_dir", row.extra.trust_dir.into());
    // what was given, or what the pane keeps; null while that is not known yet
    let flags = given.or_else(|| crate::plugins::handoff::launch_flags::of_now(sid, kind));
    v.set("flags", flags.map_or(Value::Null, |f| Value::Arr(f.into_iter().map(Value::from).collect())));
    Ok(v)
}

/// No longer keep the pane `t` names; a kept pane that is gone is named
/// by the name it was kept under.
fn off(conn: &mut Conn, ctx: &Ctx, t: &str) -> Result<Value, Reject> {
    let sid = target(ctx, t).ok();
    let gone = kept_panes::update(|rows| {
        // the pane `t` names, else a kept pane that is gone under the name `t`
        let by_sid = rows.iter().position(|r| sid.is_some() && r.sid == sid);
        let at = by_sid.or_else(|| rows.iter().position(|r| r.name.as_deref() == Some(t)));
        Ok(match at {
            Some(i) => (true, Some(rows.remove(i))),
            None => (false, None),
        })
    })
    .map_err(internal)?;
    let row = gone.ok_or_else(|| Reject::new(ErrorCode::NoSuchPane, format!("no kept pane is {t:?}")))?;
    changed();
    let id = row.sid.unwrap_or(0);
    audit(conn, ctx, "pane.keep", id, Some(b"off".to_vec()), false, "kept no longer");
    let name = sid.map_or_else(|| t.to_string(), |s| names::full_name_or_entry(s, &ctx.obs));
    Ok(answer(id, &row, &name, false))
}

fn agent_kind(key: &str) -> Option<crate::plugins::handoff::Agent> {
    use crate::plugins::handoff::Agent;
    [Agent::Claude, Agent::Codex, Agent::Gemini, Agent::Kimi].into_iter().find(|a| a.key() == key)
}

/// Pane `sid` was closed over the socket: a kept pane closed by asking
/// is kept no longer, or it would be opened again.
pub(super) fn closed(sid: u64) {
    match kept_panes::forget_sid(sid) {
        Ok(true) => {
            changed();
            marspot::lx_event!("pane_control.keep.forgotten", "a kept pane was closed; it is kept no longer", session = sid);
        }
        Ok(false) => {}
        Err(e) => marspot::lx_warn!("pane_control.keep.not_forgotten", &format!("{e}"), session = sid),
    }
}

fn answer(sid: u64, k: &Kept, name: &str, kept: bool) -> Value {
    obj([
        ("id", (sid as i64).into()),
        ("name", name.into()),
        ("kept", kept.into()),
        ("cwd", k.cwd.as_str().into()),
        ("agent", k.agent.as_str().into()),
        ("profile", k.profile.map_or(Value::Null, |p| i64::from(p).into())),
        ("model", k.model.as_deref().map_or(Value::Null, Value::from)),
    ])
}

/// Pane `sid` was given the name `name` (None: taken away): its kept row
/// is opened again under it.  A name another kept pane has is left out
/// of the row, as `pane.keep` refuses it.
pub(super) fn renamed(sid: u64, name: Option<&str>) {
    let out = kept_panes::update(|rows| {
        let clash = name.is_some_and(|n| rows.iter().any(|r| r.sid != Some(sid) && r.name.as_deref() == Some(n)));
        let Some(r) = rows.iter_mut().find(|r| r.sid == Some(sid)).filter(|r| !clash && r.name.as_deref() != name) else { return Ok((false, (false, clash))) };
        r.name = name.map(String::from);
        Ok((true, (true, false)))
    });
    match out {
        Ok((true, _)) => changed(),
        Ok((false, false)) => {}
        Ok((false, true)) => marspot::lx_warn!("pane_control.keep.name_kept_elsewhere", "another kept pane has this name; the kept row keeps its old one", session = sid),
        Err(e) => marspot::lx_warn!("pane_control.keep.name_not_kept", &format!("{e}"), session = sid),
    }
}

/// Open the kept pane `k` again, for one that is gone: in its directory,
/// under its name, with its code when no open pane holds it, and where it
/// was (a shadow pane under its parent; a top pane in a window when that
/// parent is gone); its session id.  Waits for the core: never on the
/// main thread.
pub(crate) fn open_kept(k: &Kept) -> Result<u64, Reject> {
    let h = hub().ok_or_else(|| Reject::new(ErrorCode::Unknown, "the control socket is not up yet"))?;
    let mut conn = Conn::new(h, Peer::default(), None);
    let ctx = Ctx {
        caller: CallerKey::External,
        caller_name: "marspot keep".into(),
        obs: observe::shared().fresh(observe::INTERVAL),
        cfg: h.config(),
        view: |_, w| observe::shared().fresh_within(w.age, w.wait),
    };
    let a = open_args(k, super::dispatch::alive);
    let v = ops_pane::open_kept(&mut conn, &ctx, &a, k.extra.code)?;
    v.get("id").and_then(Value::i64).map(|i| i as u64).ok_or_else(|| Reject::new(ErrorCode::Internal, "the new pane has no id"))
}

/// What `k` is opened again with; `alive`: whether a pane still runs.
pub(super) fn open_args(k: &Kept, alive: impl Fn(u64) -> bool) -> OpenArgs {
    let parent = k.extra.parent.filter(|_| k.extra.shadow).filter(|p| alive(*p));
    if k.extra.shadow && parent.is_none() {
        marspot::lx_info!("pane_control.keep.parent_gone", &format!("{} in {}: its parent is gone; opened as a top pane", k.agent, k.cwd));
    }
    OpenArgs {
        cwd: Some(k.cwd.clone()),
        shadow: parent.is_some(),
        new_window: false,
        parent: parent.map(|p| p.to_string()),
        cols: 120,
        rows: 40,
        command: None,
        name: k.name.clone(),
        agent: None,
        flags: Vec::new(),
        trust_dir: false,
    }
}
