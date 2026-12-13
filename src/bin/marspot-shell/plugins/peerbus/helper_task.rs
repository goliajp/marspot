//! Apply per-thread settings and hand over a helper task on the same
//! worker that serializes inbox binding and account moves.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use marspot_chan::{SyncSender, sync_channel};
use marspot_peer::json::{Value, obj};

use super::{Conversation, Event, SENDER, Worker};

pub(in crate::plugins) fn submission_id(sid: u64, thread: &str) -> String {
    format!("marspot-helper-{sid}-{thread}")
}

pub(super) struct Task {
    sid: u64,
    binding: Conversation,
    home: PathBuf,
    effort: String,
    text: String,
    epoch: u64,
    deadline: Instant,
    answer: SyncSender<Result<(), String>>,
}

pub(in crate::plugins) fn submit(sid: u64, binding: Conversation, home: &Path, effort: &str, text: String, epoch: u64) -> Result<(), String> {
    let (answer, response) = sync_channel(1);
    let wait = Duration::from_secs(23);
    let task = Task { sid, binding, home: home.canonicalize().map_err(|e| e.to_string())?, effort: effort.into(), text, epoch, deadline: Instant::now() + wait, answer };
    let sender = SENDER.lock().unwrap().clone().ok_or("peerbus is stopped")?;
    sender.try_send(Event::HelperTask(Box::new(task))).map_err(|_| "peerbus is unavailable")?;
    response.recv_timeout(wait).map_err(|_| "task delivery unconfirmed")?
}

impl Worker {
    pub(super) fn set_effort(&mut self, home: &Path, thread: &str, effort: &str) -> Result<(), String> {
        let params = obj([("threadId", Value::from(thread)), ("effort", effort.into())]);
        self.call(home, "thread/settings/update", params).map(|_| ()).map_err(|e| e.to_string())
    }
}

impl Task {
    pub(super) fn run(self, worker: &mut Worker) {
        let result = self.dispatch(worker);
        let _ = self.answer.try_send(result);
    }

    fn current(&self, worker: &Worker) -> bool {
        Instant::now() < self.deadline && !worker.moving(self.sid)
            && worker.bindings.get(&self.sid).is_some_and(|b| b.codex == self.binding.agent && b.thread == self.binding.id && b.home == self.home)
            && marspot_proc::proc_id(self.binding.agent.pid) == Some(self.binding.agent)
    }

    fn dispatch(&self, worker: &mut Worker) -> Result<(), String> {
        if !self.current(worker) {
            return Err("helper inbox expired or moved before effort was set".into());
        }
        let thread = self.binding.id.as_str();
        worker.set_effort(&self.home, thread, &self.effort)?;
        if !self.current(worker) {
            return Err("helper inbox expired or moved before task delivery".into());
        }
        crate::plugins::helpers::record_submission(self.sid, thread, self.epoch)?;
        let client = submission_id(self.sid, thread);
        let (queued, _) = worker.hand_over(&self.home, thread, self.text.clone(), None, client.clone());
        let queued = queued.map_err(|e| format!("task delivery unconfirmed: {e}"))?;
        if queued.get("queuedSubmission").and_then(|q| q.str_at("clientUserMessageId")) != Some(client.as_str()) {
            return Err("task delivery acknowledgement did not match".into());
        }
        crate::plugins::helpers::confirm_submission(self.sid, thread, std::iter::once(client));
        Ok(())
    }
}
