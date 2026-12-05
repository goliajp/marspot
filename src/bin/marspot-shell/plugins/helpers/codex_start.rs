//! Resolve a host helper's real inbox before returning its thread UUID.
//! CLI reasoning overrides would start an embedded daemon invisible to peerbus.
use std::path::Path;
use std::time::{Duration, Instant};

use super::super::{Shared, table::Event};
use crate::plugins::peerbus::conversation_of;

pub(super) fn bind(shared: &Shared, sid: u64, home: &Path, effort: Option<&str>) -> Result<String, String> {
    let until = Instant::now() + Duration::from_secs(20);
    let binding = loop {
        if let Some(binding) = conversation_of(sid) {
            break binding;
        }
        if Instant::now() >= until {
            return Err("timed out waiting for its verified inbox".into());
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    shared.record(sid, Event::OwnConv(binding.id.clone()));
    if let Some(effort) = effort {
        let task = std::fs::read_to_string(shared.dir_of(sid).join("task.md")).map_err(|e| e.to_string())?;
        crate::plugins::peerbus::submit(sid, binding.clone(), home, effort, task)?;
        shared.record(sid, Event::TaskDelivered);
    }
    Ok(binding.id)
}

/// Persist the destination before enqueue. A shell restart in the acknowledgement
/// window must keep the helper alive until its turn receipt can be read.
pub(in crate::plugins) fn record_submission(sid: u64, thread: &str) -> Result<(), String> {
    let shared = super::super::shared();
    if !shared.table().map.get(&sid).is_some_and(|h| h.own_conv.as_deref() == Some(thread)) {
        return Err("the helper no longer owns this thread".into());
    }
    std::fs::write(shared.dir_of(sid).join("task-submission"), thread).map_err(|e| e.to_string())
}

pub(in crate::plugins::helpers) fn pending(shared: &Shared, helper: &super::Helper) -> bool {
    helper.delivered_ms.is_none() && helper.own_conv.as_deref().is_some_and(|id|
        std::fs::read_to_string(shared.dir_of(helper.sid).join("task-submission")).is_ok_and(|saved| saved == id))
}

pub(in crate::plugins) fn confirm_submission(sid: u64, thread: &str, ids: impl Iterator<Item = String>) {
    let Some(shared) = super::super::SHARED.get() else { return };
    let table = shared.table();
    let Some(h) = table.map.get(&sid) else { return };
    if h.own_conv.as_deref() == Some(thread) && pending(shared, h)
        && {
            let client = crate::plugins::peerbus::submission_id(sid, thread);
            ids.into_iter().any(|id| id == client)
        }
    {
        shared.record(sid, Event::TaskDelivered);
    }
}
