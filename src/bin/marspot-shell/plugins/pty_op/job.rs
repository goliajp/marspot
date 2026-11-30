//! The far end of a [`super::StepKind::AwaitJob`].

use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Whoever does the work calls [`finish`](Self::finish) once, from any
/// thread, optionally with text for a later [`super::StepKind::PasteJob`]
/// to deliver.
#[derive(Default)]
pub struct Job {
    result: Mutex<Option<Result<Option<String>, String>>>,
    /// Said beside the badge while a step waits on this job.
    note: Option<String>,
    /// What a later step uses while the job is not done: the best the
    /// work has come to so far.
    partial: Mutex<Option<String>>,
    /// Past it, a wait on the job goes on as if it were done, without
    /// its text.
    deadline: Option<Instant>,
}

impl Job {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
    /// A job whose wait the badge names, for one that can take a while.
    pub fn noted(note: impl Into<String>) -> Arc<Self> {
        Arc::new(Self { note: Some(note.into()), ..Self::default() })
    }
    /// A job a wait on gives up at `deadline` and goes on, for work
    /// that can hang (a look at a network volume) and has a partial
    /// answer to go on with.
    pub fn until(deadline: Instant) -> Arc<Self> {
        Arc::new(Self { deadline: Some(deadline), ..Self::default() })
    }
    /// What the work has come to so far; a later offer replaces it.
    pub fn offer(&self, text: String) {
        *self.partial.lock().unwrap() = Some(text);
    }
    pub(crate) fn partial(&self) -> Option<String> {
        self.partial.lock().unwrap().clone()
    }
    /// Report the outcome.  Only the first report counts.
    pub fn finish(&self, r: Result<Option<String>, String>) {
        let mut slot = self.result.lock().unwrap();
        if slot.is_none() {
            *slot = Some(r);
        }
    }
    pub(crate) fn poll(&self) -> Option<Result<(), String>> {
        let done = self.result.lock().unwrap().as_ref().map(|r| r.as_ref().map(|_| ()).map_err(Clone::clone));
        done.or_else(|| self.deadline.filter(|d| Instant::now() >= *d).map(|_| Ok(())))
    }
    pub(crate) fn text(&self) -> Option<String> {
        self.result.lock().unwrap().as_ref().and_then(|r| r.as_ref().ok().cloned().flatten())
    }
    pub(super) fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }
}
