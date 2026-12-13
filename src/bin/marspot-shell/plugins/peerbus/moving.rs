//! A codex pane moving to another account: whether its session may go
//! now, and the mark that keeps messages out of the old home meanwhile.
//!
//! The session lives in the old home's daemon, which keeps it loaded
//! after the TUI is gone.  A message queued there in that gap runs a
//! turn nobody sees, in a home the pane has left; so from the moment a
//! move is decided until the old binding is gone, nothing is handed to
//! that daemon and senders are told so.

use marspot_term::id_hash::IdMap;
#[cfg(test)]
use super::connect;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use marspot_proc::{self as pidtree, ProcId};
use marspot_term::{lx_info, lx_warn};

#[cfg(test)]
pub(crate) use super::moving_release::test_turn;
pub(crate) use super::moving_release::{Released, RELEASE_WAIT};
use super::moving_release::Release;
#[path = "moving_manual.rs"]
mod manual;
#[path = "moving_timed.rs"]
mod timed;
#[path = "moving_carry.rs"]
mod carry;
pub(crate) use carry::probes;
#[cfg(test)]
pub(crate) use carry::post as post_probe;
#[cfg(test)]
pub(crate) use timed::Listener;
use super::worker::{Binding, Event, Worker};

/// What authorizes a move and whether it may interrupt a turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum MoveKind {
    Allocation,
    Quota,
    Manual { target: PathBuf },
}

/// What the codex plugin asks of the worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Ask {
    /// May the pane's session move? Marked moving when it may.
    Begin { sid: u64, codex: ProcId, kind: MoveKind },
    /// The manual switch has restored the new TUI's composer.
    Ready { sid: u64, codex: ProcId, effort: Option<String> },
    /// The move did not happen; the old process may still be there.
    End { sid: u64, codex: ProcId },
    /// The switch op is submitted: it ends with an end or with the
    /// move done, however long it waits for its turn.
    Submitted { sid: u64, codex: ProcId },
    /// The op has ended the TUI: the wait for the old home starts now.
    Terminated { sid: u64, codex: ProcId },
    /// Would `Begin` let the pane's session move?  Answered through
    /// `probes`; nothing is marked or unsubscribed.
    Probe { sid: u64, codex: ProcId },
}

/// Why a session may not move now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Held {
    NotBound,
    Moving,
    Busy,
    ChildRunning,
    Queued,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Verdict {
    Go { thread: String, home: PathBuf, released: Released },
    Held(Held),
}

/// Verdicts not yet taken; one per ask, and asks come from clicks.
const MAX_VERDICTS: usize = 64;
/// Asks other than `Begin` not yet taken, for the same reason.
const MAX_LATER: usize = 64;
/// How long after a move the next binding of its pane is still the
/// moved session's, owed the sentence that it may go on.
const GO_ON_WITHIN: Duration = Duration::from_secs(120);
/// A mark whose process is still there this long after it was set,
/// with no switch op submitted for it, belongs to a move that never
/// happened: the op is submitted on the tick after the verdict.
pub(super) const MARK_FOR: Duration = Duration::from_secs(120);


static VERDICTS: Mutex<Vec<(u64, ProcId, Verdict)>> = Mutex::new(Vec::new());
/// Manual picks and their lifecycle events wait here outside the worker's
/// channel, which drops what does not fit: a lost end leaves the pane
/// refusing mail, a lost start leaves a switch waiting for nothing.
static LATER: Mutex<Vec<Ask>> = Mutex::new(Vec::new());

/// Hand the worker `a`; false when there is no worker to take it.
pub(crate) fn ask(a: Ask) -> bool {
    let tx = super::SENDER.lock().unwrap();
    let Some(tx) = tx.as_ref() else { return false };
    if matches!(a, Ask::Probe { .. } | Ask::Begin { kind: MoveKind::Quota | MoveKind::Allocation, .. }) {
        return tx.try_send(Event::Move(a)).is_ok();
    }
    let mut q = LATER.lock().unwrap();
    if q.len() >= MAX_LATER && matches!(a, Ask::Begin { .. }) {
        return false;
    }
    q.push(a);
    // only a wake-up: the worker takes these after every event
    let _ = tx.try_send(Event::MoveEnded);
    true
}

/// Every verdict reached since the last call.
pub(crate) fn verdicts() -> Vec<(u64, ProcId, Verdict)> {
    std::mem::take(&mut *VERDICTS.lock().unwrap())
}

pub(crate) fn post(sid: u64, codex: ProcId, v: Verdict) {
    let mut q = VERDICTS.lock().unwrap();
    if q.len() == MAX_VERDICTS {
        q.remove(0);
    }
    q.push((sid, codex, v));
}

pub(super) struct Mark {
    pub codex: ProcId,
    pub at: Instant,
    /// The binding was subscribed before the move unsubscribed it.
    pub resubscribe: bool,
}

struct Continuation {
    old: ProcId,
    thread: String,
    at: Instant,
    goal: Option<carry::Goal>,
    kind: MoveKind,
    interrupted: bool,
    ready: bool,
    effort: Option<String>,
}

/// The worker's side: which panes are moving, which are owed the go-on
/// sentence once their new process binds, and whose old home is being
/// watched for letting go of the session.
#[derive(Default)]
pub(crate) struct Moves {
    pub(super) marked: IdMap<u64, Mark>,
    /// With the objective of the goal the old home had on the session.
    go_on: IdMap<u64, Continuation>,
    pub(super) releases: IdMap<u64, Release>,
}

impl Moves {
    /// When the worker next has something to look at here.
    pub(super) fn due(&self) -> Option<Instant> {
        let marks = self.marked.iter().filter(|(sid, _)| !self.in_flight(**sid)).map(|(_, m)| m.at + MARK_FOR);
        marks.chain(self.releases.values().filter_map(|r| r.next)).min()
    }

    /// A switch op for `sid` is submitted and has not ended: its mark
    /// stays until it does.
    pub(super) fn in_flight(&self, sid: u64) -> bool {
        self.releases.get(&sid).is_some_and(|r| r.submitted)
    }
}

fn alive(id: ProcId) -> bool {
    pidtree::proc_id(id.pid) == Some(id)
}

impl Worker {
    pub(super) fn on_move(&mut self, a: Ask) {
        match a {
            Ask::Begin { sid, codex, kind } => {
                let v = self.begin_move(sid, codex, kind);
                lx_info!("peerbus.move", &format!("{v:?}"), sid = sid);
                post(sid, codex, v);
            }
            Ask::Ready { sid, codex, effort } => self.manual_ready(sid, codex, effort),
            Ask::End { sid, codex } => self.end_move(sid, codex),
            Ask::Submitted { sid, codex } => self.release_submitted(sid, codex),
            Ask::Terminated { sid, codex } => self.release_clock(sid, codex),
            Ask::Probe { sid, codex } => {
                let h = self.probe(sid, codex);
                lx_info!("peerbus.move.probe", &format!("{h:?}"), sid = sid);
                carry::post(sid, codex, h);
            }
        }
    }

    /// Take the asks the codex plugin left; called after every event.
    pub(super) fn take_ends(&mut self) {
        let ends = std::mem::take(&mut *LATER.lock().unwrap());
        for a in ends {
            self.on_move(a);
        }
    }

    fn end_move(&mut self, sid: u64, codex: ProcId) {
        if self.moves.go_on.get(&sid).is_some_and(|p| p.old == codex) {
            self.moves.go_on.remove(&sid);
        }
        if self.moves.releases.get(&sid).is_some_and(|r| r.codex == codex)
            && let Some(r) = self.moves.releases.remove(&sid)
        {
            r.job.finish(Err("the switch ended".into()));
        }
        // a process already gone leaves its binding to the next
        // refresh, and the mark has to outlast that binding
        if self.moves.marked.get(&sid).is_some_and(|m| m.codex == codex) && alive(codex) {
            let m = self.moves.marked.remove(&sid).expect("checked above");
            self.resubscribe(sid, &m);
            lx_info!("peerbus.move.ended", "the session stays where it was", sid = sid);
        }
    }

    fn begin_move(&mut self, sid: u64, codex: ProcId, kind: MoveKind) -> Verdict {
        let Some(b) = self.bindings.get(&sid).filter(|b| b.codex == codex) else {
            return Verdict::Held(Held::NotBound);
        };
        if self.moves.marked.contains_key(&sid) {
            return Verdict::Held(Held::Moving);
        }
        let kind = match kind {
            MoveKind::Manual { target } => match target.canonicalize() {
                Ok(target) if target != b.home => MoveKind::Manual { target },
                _ => return Verdict::Held(Held::Unknown),
            },
            kind => kind,
        };
        let (home, thread, turn, subscribed) = (b.home.clone(), b.thread.clone(), b.active_turn.clone(), b.subscribed);
        // marked before the checks: nothing is queued between them and the move
        self.moves.marked.insert(sid, Mark { codex, at: Instant::now(), resubscribe: subscribed });
        let decision = match &kind {
            MoveKind::Manual { .. } => self.interrupt_manual(sid, &home, &thread, turn.as_deref()),
            MoveKind::Quota => Ok(self.interrupt(sid, &home, &thread, turn.as_deref())),
            MoveKind::Allocation => {
                let held = if turn.is_some() { Some(Held::Busy) } else { self.why_held(&home, &thread) };
                held.map_or(Ok(false), Err)
            }
        };
        let interrupted = match decision {
            Ok(interrupted) => interrupted,
            Err(held) => {
                self.moves.marked.remove(&sid);
                return Verdict::Held(held);
            }
        };
        // read while still subscribed: after the unsubscribe the daemon
        // may unload the thread and its goal with it
        let goal = self.goal_of(sid, &home, &thread, matches!(kind, MoveKind::Manual { .. }));
        // the daemon unloads a session only once nobody is subscribed
        // to it, so this goes now, not when the binding does
        self.unsubscribe(&home, &thread);
        if let Some(b) = self.bindings.get_mut(&sid) {
            b.stop_hearing();
        }
        self.moves.go_on.insert(sid, Continuation { old: codex, thread: thread.clone(), at: Instant::now(), goal, kind, interrupted, ready: false, effort: None });
        let released = self.watch_release(sid, codex, &home, &thread);
        Verdict::Go { thread, home, released: Released(released) }
    }

    fn resubscribe(&mut self, sid: u64, m: &Mark) {
        let Some(b) = self.bindings.get(&sid).filter(|b| m.resubscribe && b.codex == m.codex && !b.subscribed) else { return };
        let (home, thread, cwd, argv) = (b.home.clone(), b.thread.clone(), b.record.cwd.clone(), b.argv.clone());
        let (class, subscribed) = self.class_for(&home, &thread, &cwd, &argv);
        let b = self.bindings.get_mut(&sid).expect("found above");
        b.subscribed = subscribed;
        b.class = class;
        b.record.class = class;
    }

    /// Clear the marks of moves that never happened and look at the
    /// old homes being watched.
    pub(super) fn moves_due(&mut self, now: Instant) {
        let late: Vec<u64> =
            self.moves.marked.iter().filter(|(s, m)| m.at + MARK_FOR <= now && !self.moves.in_flight(**s)).map(|(s, _)| *s).collect();
        for sid in late {
            if let Some(r) = self.moves.releases.remove(&sid) {
                r.job.finish(Err("the switch never began".into()));
            }
            let codex = self.moves.marked[&sid].codex;
            let bound = self.bindings.get(&sid).is_some_and(|b| b.codex == codex);
            if alive(codex) || !bound {
                let m = self.moves.marked.remove(&sid).expect("listed above");
                lx_warn!("peerbus.move.mark_expired", "a move that never happened left its mark", sid = sid);
                self.resubscribe(sid, &m);
            } else if let Some(m) = self.moves.marked.get_mut(&sid) {
                // gone, and its binding still there: the next refresh takes both
                m.at = now;
            }
        }
        self.releases_due(now);
    }

    /// Is `sid`'s session moving?  Nothing is handed to its daemon then.
    pub(super) fn moving(&self, sid: u64) -> bool {
        self.moves.marked.contains_key(&sid)
    }

    /// The binding `b` of pane `sid` is gone.  The mark goes with it
    /// only when it is the marked process's and that process has ended:
    /// a new thread in the same TUI is not the move.
    pub(super) fn moved_out(&mut self, sid: u64, b: &Binding) {
        if self.moves.marked.get(&sid).is_some_and(|m| m.codex == b.codex) && !alive(b.codex) {
            self.moves.marked.remove(&sid);
        }
    }

    fn manual_ready(&mut self, sid: u64, old: ProcId, effort: Option<String>) {
        let Some(pending) = self.moves.go_on.get_mut(&sid).filter(|p| p.old == old) else { return };
        pending.effort = effort;
        pending.ready = true;
        pending.at = Instant::now();
        if let Some(codex) = self.bindings.get(&sid).map(|b| b.codex) {
            self.moved_in(sid, codex);
        }
    }

    /// A new process in a pane that moved has bound: tell the session
    /// it may go on, the sentence the move took the place of.
    pub(super) fn moved_in(&mut self, sid: u64, codex: ProcId) {
        self.moves.go_on.retain(|_, pending| {
            let time = if matches!(pending.kind, MoveKind::Manual { .. }) && !pending.ready {
                GO_ON_WITHIN + RELEASE_WAIT
            } else {
                GO_ON_WITHIN
            };
            pending.at.elapsed() < time
        });
        let Some(b) = self.bindings.get(&sid).filter(|b| b.codex == codex) else { return };
        if !self.moves.go_on.get(&sid).is_some_and(|pending| pending.old != codex && pending.thread == b.thread && match &pending.kind {
            MoveKind::Manual { target } => pending.ready && *target == b.home,
            MoveKind::Allocation | MoveKind::Quota => true,
        }) {
            return;
        }
        let pending = self.moves.go_on.remove(&sid).expect("matched above");
        let (home, thread) = (b.home.clone(), b.thread.clone());
        if let Some(effort) = pending.effort
            && let Err(e) = self.set_effort(&home, &thread, &effort) {
            lx_warn!("peerbus.move.effort_failed", &e, sid = sid);
        }
        // before the go-on: the goal does not follow the session to a new home
        if let Some(objective) = pending.goal {
            self.set_goal(sid, &home, &thread, &objective);
        }
        let word = match pending.kind {
            MoveKind::Quota => crate::plugins::handoff::after_quota_warning(
                pending.interrupted.then_some("切换账号时已中断本线程或其子代理正在执行的回合。"),
            ),
            MoveKind::Manual { .. } if !pending.interrupted => return,
            MoveKind::Manual { .. } | MoveKind::Allocation => crate::plugins::handoff::resume_word(),
        };
        let (r, via) = self.hand_over(&home, &thread, word, None, marspot_peer::rand::uuid_v4());
        match r {
            Ok(_) => lx_info!("peerbus.move.go_on", "the moved session was told to go on", sid = sid, via = via),
            Err(e) => {
                lx_warn!("peerbus.move.go_on_failed", &e.to_string(), sid = sid);
                if let Some(b) = self.bindings.get_mut(&sid) {
                    b.resume_unconfirmed_until = Some(Instant::now() + GO_ON_WITHIN);
                }
            }
        }
    }
}
