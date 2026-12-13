//! What other plugins may read of the worker's bindings.

use marspot_proc::ProcId;
use marspot_term::id_hash::IdMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use marspot_peer::registry::Status;

use super::refusal::TurnEnds;
use crate::host::published::Published;
use super::worker::Worker;

/// A pane's codex thread as the worker knows it, for other plugins:
/// the codex plugin restarts a pane's TUI onto the same thread.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ThreadView {
    pub codex: marspot_proc::ProcId,
    pub home: PathBuf,
    pub thread: String,
    /// The daemon says the thread is idle, with no turn running and no
    /// prompt waiting.  Only known for a thread this worker subscribed
    /// to; an unsubscribed one hears no status and reads as not idle.
    pub idle: bool,
    /// The daemon said a turn started and has not said it ended, on a
    /// thread the worker still hears turn events for.  Never a turn whose
    /// end it can no longer hear: see `Binding::stop_hearing`.
    pub turn_running: bool,
    /// How its last turns ended, as the daemon said.
    pub ends: TurnEnds,
    /// The resumed thread may have received the continuation despite an RPC error.
    pub resume_unconfirmed_until: Option<Instant>,
}

static THREADS: Published<IdMap<u64, ThreadView>> = Published::new();
static CONFLICTS: Published<IdMap<u64, (ProcId, String)>> = Published::new();
static CLAIMS: Published<IdMap<u64, Claim>> = Published::new();

#[derive(PartialEq, Eq)]
pub(super) struct Claim {
    pub(super) codex: ProcId,
    pub(super) thread: String,
    pub(super) from_title: bool,
}

/// The current process has a competing thread owner or a mismatched project.
pub(crate) fn identity_conflict(sid: u64, codex: ProcId) -> bool {
    CONFLICTS.get().is_some_and(|panes| panes.get(&sid).is_some_and(|(id, _)| *id == codex))
}

pub(crate) fn conflicting_thread(sid: u64, codex: ProcId) -> Option<String> {
    let conflicts = CONFLICTS.get()?;
    let (id, thread) = conflicts.get(&sid)?;
    (*id == codex).then(|| thread.clone())
}

/// Another pane already owns or has a claim to a proposed resume UUID.
pub(crate) fn thread_claimed_elsewhere(sid: u64, thread: &str) -> bool {
    CLAIMS.get().is_some_and(|panes| claims_thread(&panes, sid, thread))
        || CONFLICTS.get().is_some_and(|panes| panes.iter().any(|(other, (_, id))| *other != sid && id == thread))
        || threads().iter().any(|(other, view)| *other != sid && view.thread == thread)
}

pub(super) fn claims_thread(panes: &IdMap<u64, Claim>, sid: u64, thread: &str) -> bool {
    panes.iter().any(|(other, claim)| *other != sid && thread.starts_with(&claim.thread))
}

pub(super) fn publish_claims(claims: IdMap<u64, Claim>) {
    CLAIMS.publish(claims);
}

/// A client's claim can change before the worker finishes resolving its new binding.
pub(crate) fn claim_agrees(sid: u64, codex: ProcId, thread: &str) -> bool {
    title_claim(sid, codex, thread).unwrap_or(true)
}

pub(crate) fn title_claim(sid: u64, codex: ProcId, thread: &str) -> Option<bool> {
    let claims = CLAIMS.get()?;
    matches_title(&claims, sid, codex, thread)
}

pub(crate) fn same_thread(sid: u64, codex: ProcId, home: &Path, thread: &str) -> bool {
    !identity_conflict(sid, codex)
        && claim_agrees(sid, codex, thread)
        && !thread_claimed_elsewhere(sid, thread)
        && threads().get(&sid).is_some_and(|v| v.codex == codex && v.home == home && v.thread == thread)
}

fn matches_title(claims: &IdMap<u64, Claim>, sid: u64, codex: ProcId, thread: &str) -> Option<bool> {
    claims.get(&sid).filter(|c| c.from_title && c.codex == codex).map(|c| thread.starts_with(&c.thread))
}

pub(super) fn publish_conflicts(conflicts: IdMap<u64, (ProcId, String)>) {
    CONFLICTS.publish(conflicts);
}

/// Every bound codex pane's thread, by session id.
pub(crate) fn threads() -> Arc<IdMap<u64, ThreadView>> {
    THREADS.get().unwrap_or_default()
}

pub(crate) fn publish_threads(views: IdMap<u64, ThreadView>) {
    THREADS.publish(views);
}

impl super::worker::Binding {
    /// Turn events for this thread stop reaching the worker (it
    /// unsubscribed, or the daemon connection closed).  The turn it last
    /// heard start is dropped with them: its `turn/completed` would never
    /// arrive, and a switch reading it would count a pane at its prompt
    /// as busy for good.
    pub(super) fn stop_hearing(&mut self) {
        self.subscribed = false;
        self.active_turn = None;
        self.reconciled = false;
        self.turns.ends_read = false;
        // followed anew, the thread gets a fresh run of read-backs
        self.read_fails = 0;
        self.queue_fails = 0;
        self.turns.ends_fails = 0;
        self.turns.fallback.read_fails = 0;
        self.turns.ends_again_at = None;
        // the app-server that comes back may be a newer build that serves the queue
        self.queue_unserved = false;
    }
}

impl Worker {
    /// What other plugins may read of the bindings: see `ThreadView`.
    pub(super) fn publish(&self) {
        let conflicts = self.wants.iter().filter_map(|want| {
            let thread = self.unbound.get(&want.sid)?.conflicting_thread()?;
            Some((want.sid, (want.codex, thread.to_string())))
        }).collect();
        publish_conflicts(conflicts);
        let views = self
            .bindings
            .iter()
            .map(|(sid, b)| {
                let idle = b.subscribed && b.record.status == Status::Idle && b.active_turn.is_none();
                (*sid, ThreadView { codex: b.codex, home: b.home.clone(), thread: b.thread.clone(), idle, turn_running: b.active_turn.is_some(), ends: b.turns.ends.clone(), resume_unconfirmed_until: b.resume_unconfirmed_until })
            })
            .collect();
        publish_threads(views);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_current_process_claim_can_veto_a_stale_conversation() {
        let codex = ProcId { pid: 12, start_us: 4 };
        let old = ProcId { start_us: 3, ..codex };
        let mut claims = IdMap::from_iter([(7, Claim { codex, thread: "01a133f4-8e7b-7331-9630-01234".into(), from_title: true })]);
        let shown = "01a133f4-8e7b-7331-9630-0123456789ab";
        let stale = "01a133f4-8e7b-7331-9630-000000000001";
        assert_eq!(matches_title(&claims, 7, codex, shown), Some(true));
        assert_eq!(matches_title(&claims, 7, codex, stale), Some(false));
        assert_eq!(matches_title(&claims, 7, old, stale), None);
        assert_eq!(matches_title(&claims, 8, codex, stale), None);
        claims.get_mut(&7).unwrap().from_title = false;
        assert_eq!(matches_title(&claims, 7, codex, stale), None, "startup argv cannot veto a later settled title");
    }
}
