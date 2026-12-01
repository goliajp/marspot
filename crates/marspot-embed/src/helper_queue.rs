//! Helpers waiting for a place: over the host's running cap a helper
//! is recorded and queued (at most `helpers_queued`), and started by
//! the slow thread, oldest first, as places come free.  A queued
//! helper has a record but no process yet; a host that closes keeps it
//! queued for the next `open`.

use std::time::SystemTime;

use crate::error::Error;
use crate::helper_types::{EndWhy, HelperId, HelperState};
use crate::inner::{Inner, Table};
use crate::meta::Meta;
use crate::types::{AccountChoice, Event};

pub(crate) struct Queued {
    pub meta: Meta,
    pub account: AccountChoice,
    /// the agent's first message
    pub prompt: String,
}

impl Queued {
    /// A helper recorded on disk and never started, queued again.
    pub(crate) fn again(inner: &Inner, meta: Meta) -> Queued {
        let account = meta.profile.map_or(AccountChoice::Auto, AccountChoice::Profile);
        let prompt = crate::helpers::prompt_for(inner, meta.id.0);
        Queued { meta, account, prompt }
    }
}

/// Record `q` as queued, before it is put in the queue.
pub(crate) fn record(inner: &Inner, q: &Queued) -> Result<(), Error> {
    q.meta.write(&inner.root)?;
    crate::root::log_fact(&inner.root, &format!("helper-queued\t{}", q.meta.id.0)).inspect_err(|_| {
        let _ = std::fs::remove_file(inner.root.record(q.meta.id.0));
    })?;
    Ok(())
}

pub(crate) fn push(inner: &Inner, t: &mut Table, q: Queued) {
    let tag = q.meta.helper.as_ref().and_then(|h| h.tag.clone());
    inner.emit(Event::HelperState { h: HelperId(q.meta.id.0), state: HelperState::Queued, tag });
    t.queued.push_back(q);
}

/// Take queued helper `id` out of the queue.
pub(crate) fn take(t: &mut Table, id: u64) -> Option<Queued> {
    let at = t.queued.iter().position(|q| q.meta.id.0 == id)?;
    t.queued.remove(at)
}

/// Start a helper whose place is held in `starting`, and give the
/// place back.
pub(crate) fn launch(inner: &Inner, q: Queued) -> Result<(), Error> {
    let name = q.meta.name.clone();
    let r = crate::sessions::begin(inner, q.meta, q.account, Some(&q.prompt));
    inner.table().starting.retain(|(n, _)| *n != name);
    r
}

/// Start queued helpers while there are places.  One that cannot start
/// ends as `Lost`, its record gone.
pub(crate) fn start_queued(inner: &Inner) {
    loop {
        let q = {
            let mut t = inner.table();
            if t.helpers_running() >= inner.limits.helpers_running {
                return;
            }
            let Some(mut q) = t.queued.pop_front() else { return };
            // its budget counts from now, not from when it was queued
            q.meta.started_at = SystemTime::now();
            t.starting.push((q.meta.name.clone(), true));
            q
        };
        let meta = q.meta.clone();
        if launch(inner, q).is_err() {
            crate::helpers::ended(inner, &meta, EndWhy::Lost, String::new());
        }
    }
}
