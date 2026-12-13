//! Resolve a host helper's real inbox before returning its thread UUID.
//! CLI reasoning overrides would start an embedded daemon invisible to peerbus.
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use marspot_proc::{ProcId, proc_id};

use super::super::{Shared, table::Event};
use crate::plugins::peerbus::{Conversation, threads};

pub(super) fn track_launch(script: &str) -> String {
    script.replacen('\n', "\nprintf '%s\\n' \"$$\" > \"${0%/*}/launch.pid\" || exit\n", 1)
}

pub(super) fn bind(shared: &Arc<Shared>, sid: u64, home: &Path, effort: Option<&str>) -> Result<(String, Result<(), String>), String> {
    let mut launch = Launch { sid, epoch: shared.epoch(), process: Process::Waiting };
    if let Some(binding) = launch.wait(shared, Duration::from_secs(20)) {
        return Ok(launch.deliver(shared, binding, home, effort));
    }
    let (shared, home, effort) = (Arc::clone(shared), home.to_path_buf(), effort.map(str::to_string));
    marspot_term::threads::Builder::new().name("helpers-bind".into()).spawn(move || {
        if let Some(binding) = launch.wait(&shared, Duration::from_secs(60)) {
            let (_, result) = launch.deliver(&shared, binding, &home, effort.as_deref());
            if let Err(error) = result {
                marspot::lx_warn!("helpers.late_delivery", &error, sid = sid);
            }
        }
    }).map_err(|e| format!("timed out waiting for its verified inbox: {e}"))?;
    Err("timed out waiting for its verified inbox".into())
}

enum Process {
    Waiting,
    Running(ProcId),
    Gone,
}

struct Launch {
    sid: u64,
    epoch: u64,
    process: Process,
}

impl Launch {
    fn wait(&mut self, shared: &Shared, within: Duration) -> Option<Conversation> {
        let until = Instant::now() + within;
        let path = shared.dir_of(self.sid).join("launch.pid");
        while Instant::now() < until && shared.runs(self.epoch) && shared.table().map.contains_key(&self.sid) {
            if matches!(self.process, Process::Waiting)
                && let Ok(encoded) = std::fs::read_to_string(&path)
                && let Ok(pid) = encoded.trim().parse()
            {
                self.process = proc_id(pid).map_or(Process::Gone, Process::Running);
            }
            match self.process {
                Process::Running(process) if proc_id(process.pid) == Some(process) => {
                    let view = threads();
                    if let Some(binding) = view.get(&self.sid).filter(|b| b.codex == process) {
                        return Some(Conversation { agent: process, id: binding.thread.clone() });
                    }
                },
                Process::Waiting => {}
                _ => return None,
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        None
    }

    fn deliver(&self, shared: &Shared, binding: Conversation, home: &Path, effort: Option<&str>) -> (String, Result<(), String>) {
        let thread = binding.id.clone();
        if !shared.runs(self.epoch) {
            return (thread, Err("the helper service restarted during launch".into()));
        }
        shared.record(self.sid, Event::OwnConv(thread.clone()));
        let delivery = effort.map_or(Ok(()), |effort| {
            let task = std::fs::read_to_string(shared.dir_of(self.sid).join("task.md")).map_err(|e| e.to_string())?;
            crate::plugins::peerbus::submit(self.sid, binding, home, effort, task, self.epoch)
        });
        (thread, delivery)
    }
}

/// Persist the destination before enqueue. A shell restart in the acknowledgement
/// window must keep the helper alive until its turn receipt can be read.
pub(in crate::plugins) fn record_submission(sid: u64, thread: &str, epoch: u64) -> Result<(), String> {
    let shared = super::super::shared();
    if !shared.runs(epoch) || !shared.table().map.get(&sid).is_some_and(|h| h.own_conv.as_deref() == Some(thread)) {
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
        let original = "00000000-0000-7000-8000-000000000001";
        let other = "00000000-0000-7000-8000-000000000002";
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
