//! `pane.place`: a pane into a window, into the shadows, or shown in
//! its parent's place (peek), asked of the core.

use std::time::Duration;

use marspot::shell_proto::{CAP_PEEK, CAP_SHADOWS, MsgType, PanePlace, PlaceWhere, encode_pane_place};
use marspot_peer::control::{ErrorCode, Reject, Where};
use marspot_peer::json::{Value, obj};

use super::super::caller::CallerKey;
use super::super::conn::{ANSWER_WITHIN, Conn};
use super::super::dispatch::{Ctx, audit, target, typed_into, view_typing_reject};
use super::super::shadow_gate::GATE_WITHIN;
use super::super::{ops_parent, panes, shadow_tree};
use super::{Again, ask_done_within};

pub(in super::super) fn place(conn: &mut Conn, ctx: &Ctx, t: &str, w: Where, force: bool) -> Result<Value, Reject> {
    let sid = target(ctx, t)?;
    place_sid(conn, ctx, sid, w, force)
}

/// The keys the user is typing would go to another session: those into
/// the pane `sid` would be shown in or anything shown there, or, of one
/// to be shown no longer, into `sid` itself.
fn gate_view(conn: &Conn, ctx: &Ctx, sid: u64, w: Where) -> Result<(), Reject> {
    if !matches!(w, Where::Peek | Where::Unpeek) || typed_into(conn).is_none() {
        return Ok(());
    }
    let tree = conn.hub.shadow_gate.enter(GATE_WITHIN)?.tree(&ctx.view_now());
    let root = |of| shadow_tree::root_and_depth(&|s| tree.parent_of(s), of).0;
    let top = root(sid);
    match typed_into(conn) {
        Some(at) if at == sid || ((matches!(w, Where::Peek) || sid == top) && root(at) == top) => Err(view_typing_reject()),
        _ => Ok(()),
    }
}

pub(in super::super) fn place_sid(conn: &mut Conn, ctx: &Ctx, sid: u64, w: Where, force: bool) -> Result<Value, Reject> {
    let to = match w {
        Where::Window => PlaceWhere::Window,
        Where::Shadow => PlaceWhere::Shadow,
        Where::Peek => PlaceWhere::Peek,
        Where::Unpeek => PlaceWhere::Unpeek,
    };
    conn.need_caps(if matches!(w, Where::Peek | Where::Unpeek) { CAP_PEEK } else { CAP_SHADOWS })?;
    if !force {
        gate_view(conn, ctx, sid, w)?;
    }
    // only a move into the shadows can close a loop or add to a count
    let gate = if matches!(w, Where::Shadow) { Some(conn.hub.shadow_gate.enter(GATE_WITHIN)?) } else { None };
    let host_sid = match (w, ctx.caller, &gate) {
        // a pane taken out of its window becomes the shadow of the caller's;
        // checked even when the registry already names it a shadow, which
        // can run ahead of where the core holds it
        (Where::Shadow, CallerKey::Pane(c), Some(g)) if c != sid => {
            ops_parent::check(&ctx.cfg, &g.tree(&ctx.view_now()), sid, c)?;
            c
        }
        (Where::Shadow, ..) => return Err(Reject::new(ErrorCode::BadRequest, "a shadow pane needs a parent: call from another pane")),
        // viewed in the pane at the top of its parents, which the core knows
        (Where::Peek | Where::Unpeek, ..) => 0,
        _ => ctx.obs.session(sid).map_or(0, |s| panes::shadow_of(&s.entry)),
    };
    // the core waits up to ANSWER_WITHIN for the session, then answers itself
    let out = ask_done_within(
        conn,
        sid,
        MsgType::PanePlace,
        |req_id| Ok(encode_pane_place(&PanePlace { req_id, sid, to, host_sid, force })),
        Again::No,
        ANSWER_WITHIN + Duration::from_secs(2),
    );
    if let Some(g) = gate
        && out.as_ref().map_or_else(|r| r.code == ErrorCode::Unknown, |_| true)
    {
        g.record(sid, host_sid);
    }
    audit(conn, ctx, "pane.place", sid, None, false, out.as_ref().map_or_else(|r| r.code.as_str(), |_| w.as_str()));
    out.map(|_| obj([("id", (sid as i64).into()), ("where", w.as_str().into())]))
}
