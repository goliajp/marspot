//! A helper told of at a prompt before the shell started: told again
//! only when it is at another.

use std::sync::Arc;

use super::notify;
use super::work::stopped;
use super::notify::Stop;
use super::{Shared, records};

/// Helper `sid`, told of at a prompt before the shell started, is at one
/// with `screen`: told when that is known to be another.  A screen that
/// could not be read says nothing: the next look at the prompt reads it
/// again.
pub(super) fn still_blocked(s: &Arc<Shared>, sid: u64, screen: Option<String>) {
    let Some(h) = s.table().map.get(&sid).cloned() else { return };
    let Some(screen) = screen else {
        if unread(s, sid, records::now_ms()) {
            marspot::lx_info!("helpers.job", &format!("sid={sid} still_blocked: screen not read, looked at again"));
        }
        return;
    };
    s.lock().prompt_unread.remove(&sid);
    let same = notify::same_prompt(&h.blocked_prompt, &screen);
    marspot::lx_info!("helpers.job", &format!("sid={sid} still_blocked same={same}"));
    if !same {
        stopped(s, sid, Stop::Blocked, false);
    }
}

/// Helper `sid`'s screen could not be read at its prompt at `now_ms`:
/// asked about again a while later, while it is a helper.  Whether it
/// was read the last time.
pub(super) fn unread(s: &Shared, sid: u64, now_ms: u64) -> bool {
    let mut st = s.lock();
    st.table.map.contains_key(&sid) && st.prompt_unread.insert(sid, now_ms + super::turn::REREAD_MS).is_none()
}
