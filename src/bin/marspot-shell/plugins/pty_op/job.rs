//! The far end of a [`super::StepKind::AwaitJob`].

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::{Step, StepKind};

/// Run when the line of an offer is typed.
pub type OnTyped = Box<dyn FnOnce() + Send>;

/// Whoever does the work calls [`finish`](Self::finish) once, from any
/// thread, optionally with text for a later [`super::StepKind::PasteJob`]
/// to deliver.
#[derive(Default)]
pub struct Job {
    result: Mutex<Option<Result<Option<String>, String>>>,
    /// Said beside the badge while a step waits on this job.
    note: Option<String>,
    /// What a later step uses while the job is not done: the best the
    /// work has come to so far, and what to do if it is typed.
    partial: Mutex<Option<(String, OnTyped)>>,
}

impl Job {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
    /// A job whose wait the badge names, for one that can take a while.
    pub fn noted(note: impl Into<String>) -> Arc<Self> {
        Arc::new(Self { note: Some(note.into()), ..Self::default() })
    }
    /// What the work has come to so far, and `typed` to run if a
    /// [`super::StepKind::SendJob`] types it; a later offer replaces it.
    pub fn offer(&self, text: String, typed: OnTyped) {
        *self.partial.lock().unwrap() = Some((text, typed));
    }
    #[cfg(test)]
    pub(crate) fn partial(&self) -> Option<String> {
        self.partial.lock().unwrap().as_ref().map(|(t, _)| t.clone())
    }
    /// Report the outcome; true when it is the one that counts: the
    /// first, with no line typed before it.
    pub fn finish(&self, r: Result<Option<String>, String>) -> bool {
        let mut slot = self.result.lock().unwrap();
        let first = slot.is_none();
        if first {
            *slot = Some(r);
        }
        first
    }
    /// The line to type: Ok with the work's text, else Err with the
    /// latest offer and what to run once it is typed; no later outcome
    /// counts until [`unsettle`](Self::unsettle).
    pub(crate) fn settle(&self) -> Result<String, Option<(String, OnTyped)>> {
        let mut slot = self.result.lock().unwrap();
        if let Some(Ok(Some(text))) = slot.as_ref() {
            return Ok(text.clone());
        }
        slot.get_or_insert(Ok(None));
        drop(slot);
        Err(self.partial.lock().unwrap().take())
    }
    /// The line [`settle`](Self::settle) gave was not typed: the work's
    /// outcome counts again.
    pub(crate) fn unsettle(&self) {
        let mut slot = self.result.lock().unwrap();
        if matches!(slot.as_ref(), Some(Ok(None))) {
            *slot = None;
        }
    }
    pub(crate) fn poll(&self) -> Option<Result<(), String>> {
        self.result.lock().unwrap().as_ref().map(|r| r.as_ref().map(|_| ()).map_err(Clone::clone))
    }
    pub(crate) fn text(&self) -> Option<String> {
        self.result.lock().unwrap().as_ref().and_then(|r| r.as_ref().ok().cloned().flatten())
    }
    pub(super) fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }
}

impl Step {
    pub fn await_job(job: Arc<Job>) -> Self {
        Self { kind: StepKind::AwaitJob(job), timeout: Some(Duration::from_secs(30)), proceed_on_timeout: false, at_shell: None,
            label: "await_job" }
    }
    /// A wait on work that can hang (a look at a network volume) and
    /// has a partial answer to go on with: past `d`, on the run's
    /// clock, the run goes on without the work's outcome.
    pub fn await_work(job: Arc<Job>, d: Duration) -> Self {
        Self { timeout: Some(d), proceed_on_timeout: true, ..Self::await_job(job) }
    }
}
