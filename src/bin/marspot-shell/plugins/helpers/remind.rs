//! The one reminder a helper gets before its budget ends, to write its
//! handoff while it still can: [`super::budget::lead_ms`] before the
//! end, on the worker's clock with the budget itself.  It is written
//! down (`Event::Reminded`, with the end it was for) when it comes due
//! and before it is sent, so it goes once whatever happens to the
//! sending; an extension moves the end, which arms it once more.

use std::sync::Arc;

use super::Shared;
use super::table::Helper;
use crate::pane_control::names::full_name_or_entry as full_name;
use crate::plugins::claudecode::with_helpers::NOTICE_HEAD;

/// `HH:MM` of `ms` (ms after the epoch) on the local clock.
pub(super) fn clock(ms: u64) -> String {
    let (_, _, h, m) = marspot::cc_usage::local_mdhm((ms / 1000) as i64);
    format!("{h:02}:{m:02}")
}

/// The words of the reminder to a helper whose budget ends at `end_ms`,
/// `now_ms` now, that writes its result to `result`.
pub(super) fn words(end_ms: u64, now_ms: u64, result: &std::path::Path) -> String {
    let left = end_ms.saturating_sub(now_ms).div_ceil(60_000);
    format!(
        "Your time budget ends in about {left} minutes, at {}; then this pane is closed. Write your handoff now, into {}: what is done, what is left, and how to go on from here.",
        clock(end_ms),
        result.display()
    )
}

/// Whether `h` is due its reminder at `now_ms`: the end it is for, if so.
/// None once the budget ran out: the stop says it then.
pub(super) fn due(h: &Helper, now_ms: u64) -> Option<u64> {
    let end = h.deadline_ms()?;
    h.reminder_ms().filter(|at| *at <= now_ms && now_ms < end).map(|_| end)
}

/// Put `text` into helper `sid`'s inbox as marspot's notice, in the
/// helper's own class; why not, when it did not go.
pub(super) fn tell_helper(sid: u64, h: &Helper, text: &str) -> Result<(), String> {
    let obs = crate::observe::shared().fresh(crate::observe::INTERVAL);
    let body = format!("{NOTICE_HEAD} {text} {}", marspot_peer::notice::TRAILER);
    super::notify::deliver(sid, &full_name(sid, &obs), (&body, h.started.class), &obs)
}

/// Send helper `sid` the reminder written down for it.
pub(super) fn send(s: &Arc<Shared>, sid: u64) {
    let Some(h) = s.table().map.get(&sid).cloned() else { return };
    let Some(end) = h.reminded_for.filter(|e| Some(*e) == h.deadline_ms()) else { return };
    s.note_own_conv(sid);
    match tell_helper(sid, &h, &words(end, super::records::now_ms(), &s.result_path(sid))) {
        Ok(()) => marspot::lx_info!("helpers.reminded", &format!("sid={sid} end={end}")),
        Err(e) => marspot::lx_warn!("helpers.remind_failed", &format!("sid={sid}: {e}")),
    }
}
