//! The answers to the core's document-link requests, one per request id,
//! waiting for the supervisor to send them.
use marspot_json::{Value, obj};
use marspot_term::lx_info;
use std::collections::VecDeque;
use std::sync::Mutex;

use crate::plugins::peerbus;

/// The answers held at most; more than this unsent means the supervisor
/// is not taking them, and the oldest goes first.
const HELD: usize = 16;

/// The answer for request `id`: a path found in the conversation `view`,
/// or none.  Every request that carries an id is answered, because a
/// right click opens its menu only with the answer.
pub(super) struct Reply {
    pub(super) sid: u64,
    pub(super) id: i64,
    pub(super) view: Option<peerbus::ThreadView>,
    pub(super) path: Option<String>,
}

static REPLIES: Mutex<VecDeque<Reply>> = Mutex::new(VecDeque::new());

pub(super) fn answer(reply: Reply) {
    let mut replies = REPLIES.lock().unwrap_or_else(|e| e.into_inner());
    // a second answer to the same id replaces the first, and no other
    replies.retain(|r| r.id != reply.id);
    if replies.len() == HELD
        && let Some(old) = replies.pop_front()
    {
        lx_info!("codex.document_link.unsent", "too many answers were waiting; the oldest is dropped", id = old.id);
    }
    replies.push_back(reply);
    drop(replies);
    crate::pump::knock();
}

pub(super) fn no_target(sid: u64, id: i64) {
    answer(Reply { sid, id, view: None, path: None });
}

/// The oldest answer not yet sent, as the wire's json.
pub(crate) fn take_reply() -> Option<String> {
    let Reply { sid, id, view, mut path } = REPLIES.lock().ok()?.pop_front()?;
    if let Some(view) = view {
        let same = peerbus::threads()
            .get(&sid)
            .is_some_and(|v| v.thread == view.thread && v.home == view.home && v.codex == view.codex);
        if !same {
            lx_info!(
                "codex.document_link.dropped",
                "the pane's conversation changed while its label was looked up",
                sid = sid,
                thread = view.thread
            );
            path = None;
        }
    }
    let reply = obj([("id", Value::from(id)), ("path", path.map_or(Value::Null, Value::Str))]);
    Some(reply.to_json())
}
