//! Resolve a host helper's real inbox before returning its thread UUID.
//! CLI reasoning overrides would start an embedded daemon invisible to peerbus.
use std::path::Path;
use std::time::{Duration, Instant};

use super::super::{Shared, table::Event};
use crate::plugins::peerbus::conversation_of;

pub(super) fn bind(shared: &Shared, sid: u64, home: &Path, effort: Option<&str>) -> Result<(String, Result<(), String>), String> {
    let binding = wait_for_inbox(sid)?;
    let thread = binding.id.clone();
    shared.record(sid, Event::OwnConv(thread.clone()));
    let delivery = effort.map_or(Ok(()), |effort| {
        let task = std::fs::read_to_string(shared.dir_of(sid).join("task.md")).map_err(|e| e.to_string())?;
        crate::plugins::peerbus::submit(sid, binding, home, effort, task)
    });
    Ok((thread, delivery))
}

fn wait_for_inbox(sid: u64) -> Result<crate::plugins::peerbus::Conversation, String> {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(binding) = conversation_of(sid) {
            return Ok(binding);
        }
        if Instant::now() >= until {
            return Err("timed out waiting for its verified inbox".into());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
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
    pending_thread(shared, helper).is_some()
}

fn pending_thread(shared: &Shared, helper: &super::Helper) -> Option<String> {
    if helper.delivered_ms.is_some() || helper.started.agent != marspot_peer::control::AgentKind::Codex {
        return None;
    }
    std::fs::read_to_string(shared.dir_of(helper.sid).join("task-submission")).ok().filter(|thread| !thread.is_empty())
}

pub(in crate::plugins) fn confirm_submission(sid: u64, thread: &str, ids: impl Iterator<Item = String>) {
    let Some(shared) = super::super::SHARED.get() else { return };
    confirm(shared, sid, thread, ids);
}

fn confirm(shared: &Shared, sid: u64, thread: &str, mut ids: impl Iterator<Item = String>) {
    let mut client = None;
    if !ids.any(|id| id.starts_with("marspot-helper-") && &id == client.get_or_insert_with(|| crate::plugins::peerbus::submission_id(sid, thread))) {
        return;
    }
    let table = shared.table();
    let Some(h) = table.map.get(&sid) else { return };
    if pending_thread(shared, h).as_deref() == Some(thread) {
        shared.record(sid, Event::TaskDelivered);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::helpers::{rebuild, tests::started};
    use marspot_peer::control::AgentKind;
    use marspot_term::test_env::TempDir;
    use std::sync::Arc;

    #[test]
    fn helper_first_task_remains_unknown_after_restart_until_its_own_receipt() {
        let dir = TempDir::new("codex-submission");
        let log = dir.join("events.log");
        let shared = Shared::at(log.clone());
        let sid = 84;
        let original = "01a2455b-e884-7a62-9470-3966c7ef7d31";
        let other = "01a2455b-f538-77a1-a845-1ad5b97f03ac";
        shared.record(sid, Event::started(started(1, "shell", AgentKind::Codex)));
        shared.record(sid, Event::OwnConv(original.into()));
        let pane = shared.dir_of(sid);
        std::fs::create_dir_all(&pane).unwrap();
        std::fs::write(pane.join("task-submission"), original).unwrap();
        shared.record(sid, Event::OwnConv(other.into()));
        drop(shared);

        let shared = Arc::new(Shared::at(log));
        assert_eq!(rebuild::rebuild(&shared, || [sid].into_iter().collect()), 1);
        let client = crate::plugins::peerbus::submission_id;
        confirm(&shared, sid, other, [client(sid, original), client(sid, other)].into_iter());
        confirm(&shared, sid, original, [client(sid + 1, original)].into_iter());
        let table = shared.table();
        let helper = &table.map[&sid];
        assert!(pending(&shared, helper));
        assert!(helper.delivered_ms.is_none());

        confirm(&shared, sid, original, [client(sid, original)].into_iter());
        let delivered = shared.table().map[&sid].delivered_ms;
        assert!(delivered.is_some());
        confirm(&shared, sid, original, [client(sid, original)].into_iter());
        let events = std::fs::read_to_string(&shared.log).unwrap();
        assert_eq!(events.lines().filter(|line| line.contains("\ttask_delivered")).count(), 1);
    }
}
