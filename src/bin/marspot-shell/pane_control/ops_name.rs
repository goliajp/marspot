//! `pane.name`: a pane's name of its own, kept with its session id in
//! `pane-names`.  A name another pane has too is not refused: both are
//! then shown and addressed as `name#code`, so nothing is sent to the
//! wrong pane, and whoever started first decides nothing.

use marspot_peer::control::{ErrorCode, Reject};
use marspot_peer::json::{Value, obj};

use super::conn::Conn;
use super::dispatch::{Ctx, audit, target};
use super::names;

pub(super) fn set(conn: &mut Conn, ctx: &Ctx, t: &str, name: Option<&str>) -> Result<Value, Reject> {
    let sid = target(ctx, t)?;
    let was = names::full_name_or_entry(sid, &ctx.obs);
    let out = give(sid, name);
    let result = out.as_ref().map_or_else(|r| r.code.as_str(), |_| "named");
    audit(conn, ctx, "pane.name", sid, name.map(|n| n.as_bytes().to_vec()), false, result);
    out?;
    super::ops_keep::renamed(sid, name);
    let panes = names::pane_refs_in(&ctx.obs);
    let shown = marspot::pane_name::assign(&panes).into_iter().find(|(s, _)| *s == sid).map(|(_, n)| n);
    let now = names::full_name_or_entry(sid, &ctx.obs);
    Ok(obj([
        ("id", (sid as i64).into()),
        ("was", was.into()),
        ("name", now.into()),
        ("given", name.map_or(Value::Null, Value::from)),
        // the name drawn: `name#code` while another pane shares the name
        ("shown", shown.map_or(Value::Null, Value::from)),
    ]))
}

/// Give pane `sid` its name, or take it away.
pub(super) fn give(sid: u64, name: Option<&str>) -> Result<(), Reject> {
    marspot_term::pane_names::set(sid, name).map_err(|e| Reject::new(ErrorCode::Internal, format!("the pane name was not written: {e}")))
}
