//! How long a [`StepKind::Submit`](super::StepKind::Submit) waits at each
//! stage, and what it has seen since its paste went out.

use std::time::{Duration, SystemTime};

/// How long [`StepKind::Submit`] waits for the pasted text to appear
/// before sending the return anyway.
///
/// Eight seconds, because the thing being waited for is a busy program
/// getting round to its input queue.  A pane mid-task can take
/// seconds; 1.5 was enough for an idle one and not for that, which is
/// what left a sentence in a composer on 2026-09-30 after the quiet
/// window had already been added.  Sending late costs a slow sentence;
/// sending early costs a message nobody sent.
pub(super) const SUBMIT_ECHO_GRACE: Duration = Duration::from_millis(8_000);

/// How long the pane has to stay quiet, *after the text has shown up*,
/// before the return counts as arriving behind the paste.
///
/// Two attempts got here.  "It wrote something back" was not evidence
/// of anything — that interface repaints on its own, so any byte
/// satisfied it and a return went out 26 ms behind its paste.  Adding
/// this quiet window fixed four panes out of five; the fifth was
/// mid-task, painted 104 bytes of something else, and went quiet
/// without ever having drawn the paste.  Quiet is a proxy.  The text
/// on screen is the thing itself, and this now only says the repaint
/// that carried it has finished.
pub(super) const SUBMIT_QUIET: Duration = Duration::from_millis(250);

/// How long to let the composer repaint before asking whether the
/// return landed.
pub(super) const SUBMIT_VERIFY_AFTER: Duration = Duration::from_millis(600);
/// How many returns to send before leaving the line for the person.
/// Three is not a retry loop, it is "the first one was eaten, and so
/// was the second".
pub(super) const SUBMIT_MAX_RETURNS: u8 = 3;

/// How long the step is allowed to take, from the four numbers above.
///
/// It was five seconds, flat, while the step was designed to spend up
/// to eight waiting for the paste alone -- so it could never reach its
/// own grace, and the log has it giving up at 5.4 and 5.6 seconds on
/// two panes whose sentences were left sitting in their composers.
/// The grace had been raised from 1.5 to 8 to cover a busy pane; the
/// deadline was not, because it was written somewhere else and nothing
/// tied them together.
///
/// Now it is derived, so raising any of them raises this too: wait out
/// the paste, then the quiet, then up to three returns each followed
/// by a look at the composer, and two seconds of slack for a pane that
/// is slow at every one of those.
pub(super) fn submit_deadline() -> Duration {
    SUBMIT_ECHO_GRACE
        + SUBMIT_QUIET
        + SUBMIT_VERIFY_AFTER * SUBMIT_MAX_RETURNS as u32
        + Duration::from_secs(2)
}

/// What a [`StepKind::Submit`] has seen since its paste went out.
#[derive(Clone, Copy, Debug)]
pub struct SubmitState {
    pub(super) sent_at: SystemTime,
    pub(super) base_len: u64,
    pub(super) seen_len: u64,
    pub(super) changed_at: SystemTime,
    /// Set once the pasted text has been seen in the pane's output.
    /// Until then there is nothing to be quiet after.
    pub(super) showed_at: Option<SystemTime>,
    /// When the return went out, and how many have.
    pub(super) returned_at: Option<SystemTime>,
    pub(super) returns: u8,
}
