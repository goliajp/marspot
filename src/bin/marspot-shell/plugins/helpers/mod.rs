//! Helpers: an agent started by another session, in a shadow pane under
//! that session's pane, on a task; when it stops, the parent session
//! gets one message with what it wrote.
//!
//! What happened is kept as facts in `helpers/events.log`; the table in
//! memory is derived from them and rebuilt from them (and from which
//! shadow sessions are still running) when the shell starts.  The
//! requests come on the control socket's threads (`service`); waiting
//! for a helper's screen and telling the parent happen on threads of
//! their own (`work`); the plugin's tick only looks at the per-pane
//! state the shell samples anyway, at budgets and at parents with no
//! agent, and queues what is due.
//!
//! Once the app is put away and the shell stays resident, nothing here
//! runs: the plugin is stopped, which parks the worker and drops the
//! result watchers (the observer is gone then, and with it every name
//! a notice is addressed by).  Helpers keep running in their panes; the
//! next start of the plugin (in this process or the next) starts a new
//! worker, rebuilds the table and acts on what came due.

use marspot_term::id_hash::{IdMap, IdSet};
use std::path::PathBuf;
use marspot_chan::SyncSender;
use std::sync::{Arc, Mutex, OnceLock, atomic::{AtomicBool, AtomicU64}};
use std::time::Duration;

use crate::host::published::Published;

mod asking;
mod blocked;
mod budget;
mod event;
mod extend;
mod past;
mod remind;
mod resume;
mod caller_kind;
mod close;
mod container;
pub(crate) mod dialogs;
mod dirs;
mod first_screens;
mod give_up;
pub(crate) mod inbox_of;
mod launch;
pub(crate) use launch::modes::allow;
mod lost;
mod model_pick;
mod names;
mod notify;
mod pair;
mod passing;
mod pending;
mod plan;
mod plugin;
mod queue;
mod rebuild;
mod records;
mod results;
mod screen;
mod service;
mod settle;
mod started;
mod stop_all;
mod stop_at;
pub(crate) mod strip;
mod table;
mod tell;
mod tick;
pub(crate) mod titles;
mod timers;
mod turn;
mod work;
#[cfg(test)] mod tests;
#[cfg(test)] mod tests_review;
#[cfg(test)] mod tests_retry;
#[cfg(test)] mod tests_notice;
#[cfg(test)] mod tests_restart;
#[cfg(test)] mod tests_lost;
#[cfg(test)] mod tests_away;
#[cfg(test)] mod tests_trust;
#[cfg(test)] mod tests_passing;
#[cfg(test)] pub(crate) mod tests_owner;
#[cfg(test)] mod tests_smoke;
#[cfg(test)] mod tests_repeat;
#[cfg(test)] mod tests_keys;
#[cfg(test)] mod tests_ends;
#[cfg(test)] mod tests_again;
#[cfg(test)] mod tests_follow;
#[cfg(test)] mod state_golden_tests;
#[cfg(test)] mod tests_budget;
#[cfg(test)] pub(in crate::plugins) use tests::close_helper;

pub(in crate::plugins) use strip::used;
pub(in crate::plugins) use pair::{Moved, leaving, moved};
pub(in crate::plugins) use names::record_written;
use table::{Event, Table};
pub use plugin::HelpersPlugin;

/// A parent pane with no agent this long loses the helpers an agent
/// started under it.
const NO_AGENT_FOR: Duration = Duration::from_secs(10 * 60);

/// What the socket's threads, the worker and the plugin share.
pub(super) struct Shared {
    state: Mutex<State>,
    /// Held while a fact is written and applied, so the log's order is
    /// the table's; the state lock is taken only for the apply.
    writing: Mutex<()>,
    /// The table as last changed, for `helper.list`.
    published: Published<Table>,
    /// The queue of the worker of the latest start.
    jobs: Mutex<Option<SyncSender<work::Job>>>,
    /// A `Wake` sits in the queue: one is enough.
    wake_queued: AtomicBool,
    /// The app was put away: nothing more is done until the next start.
    parked: AtomicBool,
    /// Moved on by each park and each start: the threads of an earlier
    /// start end.
    epoch: AtomicU64,
    /// Moved on by what a strip shows that is not in the table.
    strip_gen: AtomicU64,
    /// A look at the codex contexts sits in the queue.
    contexts_queued: AtomicBool,
    /// Locked by the worker alone.
    contexts: Mutex<super::codex::context::Contexts>,
    log: PathBuf,
}

#[derive(Default)]
struct State {
    table: Table,
    /// One watcher of each helper's result file.
    watchers: IdMap<u64, marspot_term::fs_watch::Watcher>,
    /// Helpers being closed: no second close is queued, and their
    /// budgets are not waited on.
    closing: IdSet<u64>,
    /// Closes that failed with the pane still there: when to try again
    /// (ms after the epoch) and how many tries went.
    close_retry: IdMap<u64, (u64, u32)>,
    /// Of those, the ones closed for a parent with no agent: told as lost
    /// once the close goes.
    losing: IdSet<u64>,
    /// Parent panes seen with no agent, since when (ms after the epoch).
    no_agent: IdMap<u64, u64>,
    /// The last turn's end that was told of each claude helper
    /// (`Shared::turn_told`).
    turn_told: IdMap<u64, turn::Told>,
    /// When the last helper of each helper went (ms after the epoch).
    child_gone: IdMap<u64, u64>,
    /// Notices that could not be delivered, to try again on an event.
    undelivered: pending::Undelivered,
    /// Claude and kimi helpers given something after a stop that was
    /// told, when (ms after the epoch): no turn of theirs was seen since.
    poked: IdMap<u64, u64>,
    /// Helpers that stopped, while their session or directory may be
    /// there (`dirs`).
    stopped: IdSet<u64>,
    /// What stopped and is still listed in a strip.
    batches: strip::batch::Batches,
    /// Where each turn is, as of the last tick.
    turns: IdMap<u64, turn::Turn>,
    /// Claude and kimi helpers whose plugin has reported a turn.
    turned: IdSet<u64>,
    /// Those of them whose plugin reports one now.
    at_work: IdSet<u64>,
    /// Helpers at a prompt whose screen could not be read: when it is
    /// read again (ms after the epoch).
    prompt_unread: IdMap<u64, u64>,
    /// Claude helpers at a tool call no result follows: what their
    /// screen showed (`Shared::at_prompt`).
    asking: IdMap<u64, asking::Asked>,
    /// Claude helpers whose tool call open when last told of a prompt
    /// has ended since: a prompt like it now is another.
    answered: IdSet<u64>,
    /// Parent panes handed to another agent, not yet written down.
    moves: pair::Moves,
    /// Parent panes whose helpers wait for the name of a conversation.
    names: names::Names,
    /// What the records of the helpers' agents say of their context.
    used: IdMap<u64, strip::used::Known>,
    /// When the table was taken from the log (ms after the epoch).
    began_ms: u64,
    /// When the readings of the helpers with a stop were last looked
    /// at (ms after the epoch), and why each one at its stop was
    /// stopped, until its notice says so (`stop_at`).
    stop_at_last: u64,
    stop_at_why: IdMap<u64, String>,
}

pub(in crate::plugins) use service::codex_start::{confirm_submission, record_submission};

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

fn shared() -> &'static Arc<Shared> {
    SHARED.get_or_init(|| Arc::new(Shared::at(records::dir().join("events.log"))))
}

/// Input reached pane `sid` by a message into its inbox.
pub(in crate::plugins) fn input_seen(sid: u64) {
    if let Some(s) = SHARED.get() {
        s.input_seen(sid);
    }
}

impl Shared {
    fn at(log: PathBuf) -> Shared {
        Shared {
            state: Mutex::new(State::default()),
            writing: Mutex::new(()),
            published: Published::with(Table::default()),
            jobs: Mutex::new(None),
            wake_queued: AtomicBool::new(false),
            parked: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            strip_gen: AtomicU64::new(0),
            contexts_queued: AtomicBool::new(false),
            contexts: Mutex::default(),
            log,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Write the fact down, then let it change the table.  The file is
    /// written outside the state lock, which the main loop's tick takes.
    fn record(&self, sid: u64, ev: Event) {
        self.record_at(sid, records::now_ms(), ev);
    }

    /// [`Shared::record`] of what happened at `now`.
    fn record_at(&self, sid: u64, now: u64, ev: Event) {
        self.write(sid, now, ev, true);
    }

    /// Write down what the main loop saw at `at_ms` and changed the table
    /// by then.
    fn record_seen(&self, sid: u64, at_ms: u64, ev: Event) {
        self.write(sid, at_ms, ev, false);
    }

    fn write(&self, sid: u64, now: u64, ev: Event, apply: bool) {
        let _w = self.writing.lock().unwrap_or_else(|p| p.into_inner());
        records::append(&self.log, records::ROTATE_AT, &self.table(), sid, now, &ev);
        // where a pane that stopped was
        let obs = matches!(ev, Event::Stopped { .. }).then(|| crate::observe::shared().latest());
        let mut guard = self.lock();
        let st = &mut *guard;
        let parent = st.table.map.get(&sid).map(|h| h.started.parent);
        if st.table.map.get(&sid).is_some_and(|h| turn::pokes(h, &ev)) {
            st.poked.insert(sid, now);
        }
        if matches!(ev, Event::BlockedNoticed { .. }) {
            st.answered.remove(&sid);
        }
        let contained = st.table.map.get(&sid).is_some_and(|h| h.contained());
        if apply {
            st.batches.apply(&mut st.table, sid, now, &ev, &|sid| strip::above(obs.as_deref()?, sid));
        }
        if matches!(ev, Event::Stopped { .. }) {
            st.stopped.insert(sid);
            st.watchers.remove(&sid);
            st.turned.remove(&sid);
            st.at_work.remove(&sid);
            st.poked.remove(&sid);
            st.prompt_unread.remove(&sid);
            st.asking.remove(&sid);
            st.answered.remove(&sid);
            st.closing.remove(&sid);
            st.close_retry.remove(&sid);
            st.losing.remove(&sid);
            st.turn_told.remove(&sid);
            st.child_gone.remove(&sid);
            if let Some(p) = parent.filter(|p| st.table.map.contains_key(p)) {
                st.child_gone.insert(p, now);
            }
        }
        // the strips read more of the state than the table: a write that
        // leaves the table as it was still has them made again
        if !self.published.publish(st.table.clone()) {
            self.strip_changed();
        }
        drop(guard);
        if contained && matches!(ev, Event::Stopped { .. }) {
            container::remove_later(sid, self.root());
        }
        // a new deadline, or a notice held back: the worker's sleep changes
        if matches!(ev, Event::TaskDelivered | Event::NoticeSuppressed { .. } | Event::Extended { .. }) {
            self.wake();
        }
        // when the plugin next wants a tick may have changed
        if let Some(h) = crate::pane_control::hub() {
            h.knock();
        }
    }

    fn table(&self) -> Arc<Table> {
        self.published.get().unwrap_or_default()
    }

    fn input_seen(&self, sid: u64) {
        if self.table().map.get(&sid).is_some_and(|h| h.noticed) {
            self.record(sid, Event::InputSeen);
        }
    }
}
