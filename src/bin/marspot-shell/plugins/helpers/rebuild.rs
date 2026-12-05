//! The table at the shell's start: from the log and the sessions still
//! running.

use marspot_term::id_hash::IdSet;
use std::cell::OnceCell;
use std::sync::Arc;

use super::Shared;
use super::table::Event;
use super::work::Job;
use crate::observe::Observation;
use crate::pane_control::names::full_name_or_entry as full_name;

/// The shadow panes running now.
pub(super) fn live_shadows() -> IdSet<u64> {
    let obs = crate::observe::shared().fresh(std::time::Duration::ZERO);
    obs.live().filter(|x| x.entry.shadow_of != 0).map(|x| x.entry.id).collect()
}

/// Start the worker and rebuild the table; how many helpers carried
/// over.
pub(super) fn begin(s: &Arc<Shared>, live: impl FnOnce() -> IdSet<u64>) -> std::io::Result<usize> {
    super::work::start(Arc::clone(s))?;
    let n = rebuild(s, live);
    super::names::at_start(s);
    // the worker worked out its sleep before there was a table
    s.wake();
    Ok(n)
}

/// Rebuild the table from the log and the sessions still running; close
/// helpers whose task never went in; drop directories of helpers that
/// are gone, unless the log cannot be read.  How many carried over.  `live`: the shadow panes running,
/// looked up once the log is read, so that a helper in it that is not
/// among them is gone.  The worker may close one before this is done:
/// it counts as carried over all the same.
pub(super) fn rebuild(s: &Arc<Shared>, live: impl FnOnce() -> IdSet<u64>) -> usize {
    let known = reload(s, &|| crate::observe::shared().fresh(crate::observe::INTERVAL));
    let sids: Vec<u64> = s.table().map.keys().copied().collect();
    let live = live();
    let carried = sids.iter().filter(|sid| live.contains(sid)).count();
    let (boot, now) = (super::lost::boot_ms(), super::records::now_ms());
    let obs = crate::observe::shared().fresh(crate::observe::INTERVAL);
    for sid in sids.into_iter().filter(|sid| !live.contains(sid)) {
        // gone while no shell ran: nobody stopped it, nobody told of it
        if let Some(h) = s.table().map.get(&sid).cloned() {
            let (why, at) = super::lost::at_start(&h, boot, now);
            super::lost::note(s, &h, full_name(sid, &obs), why, at);
        }
        s.record(sid, Event::Stopped { exited: true });
    }
    super::lost::expire(s, now);
    for sid in s.table().lost.keys() {
        if !s.queue(Job::TellLost { sid: *sid }) {
            marspot::lx_warn!("helpers.not_queued", &format!("sid={sid} tell_lost"));
        }
    }
    if known {
        s.sweep_dirs_where(|sid| !live.contains(&sid));
    }
    let t = s.table();
    super::container::sweep(s, live);
    for h in t.map.values() {
        if h.preparing {
            s.watch_result(h.sid);
            super::container::prepare(s, h.sid, h.started.agent);
            continue;
        }
        if h.delivered_ms.is_none() && !super::service::codex_start::pending(s, h) {
            s.queue_closing(h.sid, Job::Close { sid: h.sid, tell: Some("was started, but its task had not gone in when marspot restarted; it was closed.") });
            continue;
        }
        s.watch_result(h.sid);
        s.missed_result(h);
        super::settle::resume(s, h.sid, h.started.agent);
        if super::tell::result_untold(h) && !s.queue(Job::Retell { sid: h.sid }) {
            marspot::lx_warn!("helpers.not_queued", &format!("sid={} retell", h.sid));
        }
    }
    carried
}

/// Take the table and who stopped from the log; false when it cannot be
/// read, with the table as it was.  `look` waits for a walk: it is asked
/// only for a helper whose top pane the log does not say.
pub(super) fn reload(s: &Shared, look: &dyn Fn() -> Arc<Observation>) -> bool {
    // a fact written between the read and the swap would be lost
    let _w = s.writing.lock().unwrap_or_else(|p| p.into_inner());
    let obs = OnceCell::new();
    let replayed = super::records::replay(&s.log, &|sid| super::strip::above(obs.get_or_init(look), sid));
    let mut st = s.lock();
    let known = match replayed {
        Ok(r) => {
            st.table = r.table;
            st.batches = r.batches;
            st.stopped.extend(r.stopped);
            true
        }
        Err(e) => {
            marspot::lx_warn!("helpers.log_unreadable", &format!("{}: {e}", s.log.display()));
            false
        }
    };
    st.began_ms = super::records::now_ms();
    st.poked = super::turn::poked_at_start(&st.table, st.began_ms);
    if !s.published.publish(st.table.clone()) {
        s.strip_changed();
    }
    known
}
