//! The helpers' threads: one worker that tells parents and closes
//! helpers, in order; one per helper until it is past its first
//! screens (`first_screens`); and, for the agents no plugin reports turns for
//! (codex, gemini), one per helper asleep on a quiet wait in its pane.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use marspot_chan::{Receiver, RecvTimeoutError, sync_channel};

use super::close::close;
use super::notify::{self, Stop, Verdict};
use super::pending::{Notice, front_of};
use super::give_up::{self, record_stop};
pub(super) use super::blocked::still_blocked;
#[cfg(test)]
pub(super) use super::blocked::unread;
use super::table::Event;
use super::{Shared, records};
use crate::observe::Observation;
use crate::pane_control::names::full_name_or_entry as full_name;
use crate::plugins::claudecode::with_helpers::{NOTICE_HEAD, drain_account_changes};

const JOBS: usize = 64;

pub(super) enum Job {
    /// Something came due sooner: work out the sleep again.
    Wake,
    Stopped { sid: u64, stop: Stop, by_screen: bool },
    /// At an approval prompt, told of one before the shell started.
    StillBlocked { sid: u64 },
    /// Tell the stops the rate held back.
    Release { sid: u64 },
    /// Close a helper; `tell`: say why to its parent.
    Close { sid: u64, tell: Option<&'static str> },
    /// Its session was missing from the last walk: close it if a fresh
    /// one agrees.
    Gone { sid: u64 },
    /// Look at how large the codex helpers' contexts are.
    Contexts,
    /// Look at the readings of the helpers with a stop.
    StopAt,
    /// Write down what the main loop saw at `at_ms`.
    Fact { sid: u64, at_ms: u64, ev: Box<Event> },
    /// Try an undelivered notice again.
    Redeliver { sid: u64 },
    /// Tell the parent the result of a stop written before a restart.
    Retell { sid: u64 },
    /// Read whether a claude helper's screen shows a prompt, at the tool
    /// call recorded at `since`.
    ReadPrompt { sid: u64, since: u64 },
    /// Close a helper whose parent pane has had no agent, and tell of it.
    Lose { sid: u64 },
    /// Tell of a loss written before.
    TellLost { sid: u64 },
}

impl Job {
    /// The helper it is about; 0 for none.
    pub fn sid(&self) -> u64 {
        match self {
            Job::Wake | Job::Contexts | Job::StopAt => 0,
            Job::Stopped { sid, .. } | Job::StillBlocked { sid } | Job::Release { sid } | Job::Close { sid, .. } | Job::Gone { sid } | Job::Fact { sid, .. } | Job::Redeliver { sid } | Job::Retell { sid } | Job::ReadPrompt { sid, .. } | Job::Lose { sid } | Job::TellLost { sid } => *sid,
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Job::Wake => "wake",
            Job::Stopped { .. } => "stopped",
            Job::StillBlocked { .. } => "still_blocked",
            Job::Release { .. } => "release",
            Job::Close { .. } => "close",
            Job::Gone { .. } => "gone",
            Job::Contexts => "contexts",
            Job::StopAt => "stop_at",
            Job::Fact { .. } => "fact",
            Job::Redeliver { .. } => "redeliver",
            Job::Retell { .. } => "retell",
            Job::ReadPrompt { .. } => "read_prompt",
            Job::Lose { .. } => "lose",
            Job::TellLost { .. } => "tell_lost",
        }
    }
}

/// Start a worker for this start of the plugin, and queue to it from now
/// on; one from an earlier start ends after the job it is at.
pub(super) fn start(s: Arc<Shared>) -> std::io::Result<()> {
    let (tx, rx) = sync_channel(JOBS);
    let epoch = s.arm(tx);
    let w = Arc::clone(&s);
    let spawned = marspot_term::threads::Builder::new().name("helpers".into()).spawn(move || run(&w, rx, epoch));
    if spawned.is_err() {
        s.park();
    }
    spawned.map(drop)
}

/// Jobs as they come, and what the clock brings, in one order.
fn run(s: &Arc<Shared>, rx: Receiver<Job>, epoch: u64) {
    loop {
        let job = match super::timers::sleep_for(s) {
            Some(d) => match rx.recv_timeout(d) {
                Ok(j) => Some(j),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            },
            None => match rx.recv() {
                Ok(j) => Some(j),
                Err(_) => return,
            },
        };
        if ended(s, epoch) {
            return;
        }
        if let Some(job) = job {
            handle(s, job);
        }
        // a job can take a minute: a start since then has a worker of its own
        if ended(s, epoch) {
            return;
        }
        account_changes(s);
        super::pair::write_moves(s);
        super::names::on_change(s);
        for job in super::timers::due_jobs(s, epoch, records::now_ms(), super::timers::no_agent_now) {
            if ended(s, epoch) {
                return;
            }
            handle(s, job);
        }
    }
}

/// Whether the start this worker belongs to is over.
fn ended(s: &Shared, epoch: u64) -> bool {
    let over = s.epoch.load(Ordering::Acquire) != epoch;
    if over {
        marspot::lx_info!("helpers.parked", "the app was put away or started again; this helpers worker ends");
    }
    over
}

/// A helper moved to another account after a refusal: that is where it
/// runs now.
pub(super) fn account_changes(s: &Shared) {
    for c in drain_account_changes() {
        if s.table().map.contains_key(&c.sid) {
            s.record(c.sid, Event::AccountChanged(format!("P{}", c.to)));
        }
    }
}

fn handle(s: &Arc<Shared>, job: Job) {
    match job {
        Job::Wake => s.wake_queued.store(false, Ordering::Release),
        Job::Stopped { sid, stop, by_screen } => {
            marspot::lx_info!("helpers.job", &format!("sid={sid} stopped {stop:?} by_screen={by_screen}"));
            stopped(s, sid, stop, by_screen);
        }
        Job::StillBlocked { sid } => still_blocked(s, sid, super::tell::screen_of(sid)),
        Job::Release { sid } => {
            if let Some(h) = s.table().map.get(&sid).cloned().filter(|h| h.suppressed > 0 && h.may_notify(records::now_ms())) {
                marspot::lx_info!("helpers.job", &format!("sid={sid} release"));
                // a held stop at a prompt is still one
                super::tell::tell(s, &h, if h.held_blocked { Stop::Blocked } else { Stop::Idle });
            }
        }
        Job::Close { sid, tell } => {
            marspot::lx_info!("helpers.job", &format!("sid={sid} close told={}", tell.is_some()));
            let h = s.table().map.get(&sid).cloned();
            let name = full_name(sid, &crate::observe::shared().fresh(crate::observe::INTERVAL));
            // closed first: it waits for a core that is still starting
            if close(s, sid)
                && let (Some(why), Some(h)) = (tell, h)
            {
                let text = format!("{NOTICE_HEAD} Helper \"{}\" {why} {}", notify::shown(&name), marspot_peer::notice::TRAILER);
                send(s, sid, Notice { parent: h.started.parent, body: text, class: h.started.class, ..Notice::default() });
            }
        }
        Job::Gone { sid } => {
            if crate::observe::shared().fresh(crate::observe::INTERVAL).session(sid).is_none() {
                close(s, sid);
            } else {
                s.lock().closing.remove(&sid);
            }
        }
        Job::Contexts => s.look_at_contexts(&crate::plugins::peerbus::threads()),
        Job::StopAt => {
            for j in super::stop_at::check(s) {
                handle(s, j);
            }
        }
        Job::Fact { sid, at_ms, ev } => {
            if s.table().map.contains_key(&sid) {
                s.record_seen(sid, at_ms, *ev);
            }
        }
        Job::ReadPrompt { sid, since } => s.read_prompt(sid, since),
        Job::Lose { sid } => super::lost::lose(s, sid),
        Job::TellLost { sid } => super::lost::tell(s, sid),
        Job::Retell { sid } => super::tell::retell(s, sid, &crate::observe::shared().fresh(crate::observe::INTERVAL)),
        Job::Redeliver { sid } => {
            let n = s.lock().undelivered.take(sid);
            if let Some(n) = n {
                marspot::lx_info!("helpers.job", &format!("sid={sid} redeliver try={}", n.tries + 1));
                send(s, sid, n);
            }
        }
    }
}

/// Send notice `n` about helper `sid` to its parent as named now.  The
/// facts it stands for are written once it went; one that did not go is
/// kept for the parent's next program.  Nothing here waits: a parent
/// whose agent is not named or has no inbox yet (the shell names its
/// panes a moment after it starts; an agent registers a moment after it
/// starts) is tried again on the worker's clock (`pending`).
pub(super) fn send(s: &Shared, sid: u64, mut n: Notice) {
    s.lock().undelivered.superseded(sid);
    let obs = give_up::look();
    let parent = full_name(n.parent, &obs);
    n.tries += 1;
    match notify::deliver(n.parent, &parent, (&n.body, n.class), &obs) {
        Ok(()) => {
            marspot::lx_info!("helpers.notice", &format!("sid={sid}: delivered"));
            if s.table().map.contains_key(&sid) {
                for ev in n.events {
                    s.record(sid, ev);
                }
            }
            super::lost::delivered(s, sid, n.keep_until.is_some());
        }
        Err(e) => not_delivered(s, sid, n, &e, &obs, records::now_ms()),
    }
}

/// Keep `n`, refused with `e` at `now_ms` by its parent as `obs` shows
/// it.  What the refusal means and the program a later one is compared
/// with come from the one look: a program that came since is a change.
pub(super) fn not_delivered(s: &Shared, sid: u64, mut n: Notice, e: &str, obs: &Observation, now_ms: u64) {
    if let Some(why) = give_up::reason(&n, obs, now_ms) {
        return give_up::give_up(s, sid, n, why, e);
    }
    let front = front_of(obs, n.parent);
    let registering = front.is_some_and(|pgid| pgid != 0) && super::pending::not_ready(e);
    n.failed(registering, front, now_ms);
    // a shell has no inbox: what waits is the next program, and that may
    // be never
    if n.out_of_retries() || super::tick::shell_in_front(obs, n.parent) {
        record_stop(s, sid, &mut n);
    }
    match n.retry_ms {
        Some(at) => marspot::lx_info!("helpers.notice", &format!("sid={sid}: not delivered, again at {at}: {e}")),
        None => marspot::lx_warn!("helpers.notice", &format!("sid={sid}: not delivered (try {}): {e}", n.tries)),
    }
    if !hold(s, sid, n) {
        marspot::lx_warn!("helpers.notice_dropped", &format!("sid={sid}: not delivered in {} tries", super::pending::TRIES));
    }
}

/// Keep undelivered notice `n` of helper `sid`; false when it is
/// dropped.
pub(super) fn hold(s: &Shared, sid: u64, n: Notice) -> bool {
    let (kept, evicted) = s.lock().undelivered.keep_evicting(sid, n);
    // one put out is not tried again: its stop is a fact now
    if let Some((old, mut o)) = evicted {
        let why = if old == sid { "every loss held gives up later".to_string() } else { format!("put out for sid={sid}") };
        marspot::lx_warn!("helpers.notice_dropped", &format!("sid={old}: {why}, past the cap"));
        record_stop(s, old, &mut o);
        if o.keep_until.is_some() {
            super::lost::done(s, old, "dropped");
        }
    }
    s.strip_changed();
    if let Some(h) = crate::pane_control::hub() {
        h.knock();
    }
    // the worker of a later start may be the one to try it
    s.wake();
    kept
}

pub(super) fn stopped(s: &Arc<Shared>, sid: u64, stop: Stop, by_screen: bool) {
    stopped_at(s, sid, stop, by_screen, || super::tell::screen_of(sid));
}

/// [`stopped`], with `screen` reading the helper's screen.  A prompt it
/// was told of and has had no input at since is not told again, however
/// it was seen this time, while the tool call it was at is open: one
/// like it at the next call (the same command tried again once answered)
/// is another.
pub(super) fn stopped_at(s: &Arc<Shared>, sid: u64, stop: Stop, by_screen: bool, screen: impl FnOnce() -> Option<String>) {
    let Some(h) = s.table().map.get(&sid).cloned() else { return };
    let told = stop == Stop::Blocked && h.noticed && h.blocked_told && !h.result_new && !s.lock().answered.contains(&sid);
    if told && screen().is_some_and(|t| notify::same_prompt(&h.blocked_prompt, &t)) {
        return marspot::lx_info!("helpers.job", &format!("sid={sid} blocked at the prompt told of, not told again"));
    }
    match notify::verdict(&h, stop, by_screen, records::now_ms()) {
        Verdict::Skip => return,
        Verdict::Hold => return s.record(sid, Event::NoticeSuppressed { blocked: stop == Stop::Blocked }),
        Verdict::Send => super::tell::tell(s, &h, stop),
    }
    if stop.is_last() {
        close(s, sid);
    }
}
