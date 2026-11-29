//! `pane.keep`: put a pane in `kept-panes.tsv`, or take it out.

use marspot_peer::control::{ErrorCode, KeepArgs, Reject};
use marspot_peer::json::{Value, obj};
use marspot_term::kept_panes::{self, Kept};

use super::conn::Conn;
use super::dispatch::{Ctx, audit, target};
use super::names;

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
    let agent = a.agent.map(|k| k.as_str().to_string()).or_else(|| agent_in(sid));
    let agent = agent.ok_or_else(|| Reject::new(ErrorCode::BadRequest, "no agent runs in that pane: say which with `agent`"))?;
    if let Some(n) = a.profile
        && !agent_kind(&agent).is_some_and(|k| crate::plugins::handoff::profiles(k).iter().any(|(p, _)| *p == n))
    {
        return Err(Reject::new(ErrorCode::NoAccount, format!("{agent} has no account P{n} on this machine")));
    }
    let cwd = names::cwd_of(sid, &ctx.obs).or_else(|| names::cwd_of_entry(sid)).ok_or_else(|| Reject::new(ErrorCode::NoSuchPane, "the pane's directory is not known"))?;
    let row = Kept { name: marspot_term::pane_names::name_of(sid), cwd, agent, profile: a.profile, model: a.model.clone(), sid: Some(sid) };
    kept_panes::check(&row).map_err(|e| Reject::new(ErrorCode::BadRequest, e))?;
    let out = kept_panes::keep(row.clone()).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => Reject::new(ErrorCode::BadRequest, e.to_string()),
        std::io::ErrorKind::QuotaExceeded => Reject::new(ErrorCode::LimitCount, e.to_string()),
        _ => internal(e),
    });
    audit(conn, ctx, "pane.keep", sid, Some(row.agent.as_bytes().to_vec()), false, out.as_ref().map_or_else(|r| r.code.as_str(), |_| "kept"));
    out?;
    Ok(answer(sid, &row, &names::full_name_or_entry(sid, &ctx.obs), true))
}

/// No longer keep the pane `t` names; a kept pane that is gone is named
/// by the name it was kept under.
fn off(conn: &mut Conn, ctx: &Ctx, t: &str) -> Result<Value, Reject> {
    let sid = target(ctx, t).ok();
    let gone = kept_panes::update(|rows| {
        let at = rows.iter().position(|r| (sid.is_some() && r.sid == sid) || (sid.is_none() && r.name.as_deref() == Some(t)));
        Ok(match at {
            Some(i) => (true, Some(rows.remove(i))),
            None => (false, None),
        })
    })
    .map_err(internal)?;
    let row = gone.ok_or_else(|| Reject::new(ErrorCode::NoSuchPane, format!("no kept pane is {t:?}")))?;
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
        Ok(true) => marspot::lx_event!("pane_control.keep.forgotten", "a kept pane was closed; it is kept no longer", session = sid),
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
