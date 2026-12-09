//! The thread that writes the app's leases for the main loop.
//!
//! Producers never wait and touch no file: a changed tally only marks
//! its pool, and moves queue up to `MOVES_CAP`, the oldest dropped past
//! it.  The thread takes the pick lock first and only then takes what
//! is pending, and it writes each marked pool's tally as it is at that
//! moment.  So a helper start, which holds the lock from its choice to
//! its own write, is never undone by an older tally written after it,
//! and nothing it placed waits outside the lock for this thread.  The
//! thread sleeps on a condition variable while nothing is pending, with
//! no timer; after a lock it could not get it tries again at the next
//! change or after `RETRY`, whichever comes first, so what is pending
//! reaches the disk even when nothing changes again.

use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use marspot_accounts::{Agent, FileLock, Lease, facts, lease};

use super::super::Pool;
use crate::plugins::allocation::Class;

/// Moves waiting at most; a burst past it keeps the newest.
const MOVES_CAP: usize = 64;

/// After a pick lock it could not get, how long the thread waits for a
/// change before trying again anyway.
const RETRY: Duration = Duration::from_secs(5);

/// A tally entry: account, class, when it was placed, and how long it
/// runs where that is known (a batch command), hours.
pub(in crate::plugins) type Entry = (u8, Class, i64, Option<f64>);

/// A pane moved: session, account, class, when.
type Move = (u64, u8, Class, i64);

#[derive(Default)]
struct Pending {
    /// The pools whose tally changed since it was last written.
    tallies: [bool; 3],
    moves: Vec<Move>,
    /// Refusals to append to the day's Claude facts.
    refusals: Vec<facts::Line>,
    /// Counts every change handed over, so a pass that could not get
    /// the lock waits for the next one rather than trying at once.
    changes: u64,
}

impl Pending {
    fn empty(&self) -> bool {
        self.moves.is_empty() && self.refusals.is_empty() && !self.tallies.iter().any(|t| *t)
    }
}

static PENDING: Mutex<Pending> = Mutex::new(Pending { tallies: [false; 3], moves: Vec::new(), refusals: Vec::new(), changes: 0 });
static WAKE: Condvar = Condvar::new();

fn pending() -> std::sync::MutexGuard<'static, Pending> {
    PENDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let spawned = marspot_term::threads::Builder::new().name("accounts-leases".into()).spawn(run);
        if let Err(e) = spawned {
            marspot::lx_warn!("accounts.writer_failed", &format!("{e}"));
        }
    });
}

/// Hand `f`'s change over and wake the thread, unless the directory is
/// known to be missing.  Whether it exists is found out on the thread.
fn hand_over(f: impl FnOnce(&mut Pending)) {
    if super::known_missing() {
        return;
    }
    {
        let mut p = pending();
        f(&mut p);
        p.changes += 1;
    }
    start();
    WAKE.notify_one();
}

/// The tally of `pool` changed.
pub(in crate::plugins) fn mirror(pool: Pool) {
    hand_over(|p| p.tallies[pool as usize] = true);
}

/// Pane `sid` was sent to account `to` at `at`, running `class`.
pub(in crate::plugins) fn moved(sid: u64, to: u8, class: Class, at: i64) {
    hand_over(|p| {
        if p.moves.len() >= MOVES_CAP {
            p.moves.remove(0);
        }
        p.moves.push((sid, to, class, at));
    });
}

/// Pane `sid`'s account `profile` refused it (`what`) at `at`.
pub(in crate::plugins) fn refused(sid: u64, profile: u8, what: String, at: i64) {
    hand_over(|p| {
        if p.refusals.len() >= MOVES_CAP {
            p.refusals.remove(0);
        }
        p.refusals.push(facts::Line { at, kind: "refused".into(), holder: "app".into(), profile: Some(profile), model: None, session: sid, detail: what });
    });
}

/// Wait until something is pending and, after a failed lock (`retry`:
/// the change count then and when to try again), until a change came
/// after it or the time to try again; then take the refusals.
fn wait(retry: Option<(u64, Instant)>) -> (Vec<facts::Line>, u64) {
    let mut p = pending();
    loop {
        let due = match retry {
            Some((seen, at)) if !p.empty() && p.changes == seen => Some(at),
            _ => None,
        };
        match due {
            None if !p.empty() => break,
            None => p = WAKE.wait(p).unwrap_or_else(std::sync::PoisonError::into_inner),
            Some(at) => {
                let left = at.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                p = WAKE.wait_timeout(p, left).unwrap_or_else(std::sync::PoisonError::into_inner).0;
            }
        }
    }
    (std::mem::take(&mut p.refusals), p.changes)
}

fn run() {
    let mut retry = None;
    loop {
        let (refusals, changes) = wait(retry);
        retry = None;
        let Some(d) = super::dir() else {
            *pending() = Pending::default();
            continue;
        };
        for line in &refusals {
            if let Err(e) = facts::append(d, Agent::Claude, facts::Weight::Fact, line) {
                marspot::lx_warn!("accounts.fact_write_failed", &e.to_string());
            }
        }
        {
            let p = pending();
            if p.moves.is_empty() && !p.tallies.iter().any(|t| *t) {
                continue;
            }
        }
        #[cfg(test)]
        hooks::waiting(true);
        let lock = FileLock::pick(d);
        #[cfg(test)]
        hooks::waiting(false);
        let lock = match lock {
            Ok(l) => l,
            Err(e) => {
                // what is pending stays, for the next change or the retry
                marspot::lx_warn!("accounts.lease_write_waits", &e.to_string());
                retry = Some((changes, Instant::now() + RETRY));
                continue;
            }
        };
        let (tallies, moves) = {
            let mut p = pending();
            (std::mem::take(&mut p.tallies), std::mem::take(&mut p.moves))
        };
        for (i, marked) in tallies.into_iter().enumerate() {
            if marked {
                apply_tally(POOLS[i], &super::tally(POOLS[i]), &lock);
            }
        }
        for m in moves {
            apply_move(m, &lock);
        }
        #[cfg(test)]
        hooks::pass_done();
    }
}

const POOLS: [Pool; 3] = [Pool::Claude, Pool::Codex, Pool::Kimi];

/// The tally of `pool` as it is now, written under `lock`.  What is
/// pending is left to the thread, which writes the then current tally.
pub(super) fn flush(pool: Pool, lock: &FileLock) {
    apply_tally(pool, &super::tally(pool), lock);
}

/// The app's leases that count, read under `lock`.
fn own(lock: &FileLock) -> Option<Vec<Lease>> {
    let d = super::dir()?;
    match lease::sweep(d, marspot_accounts::unix_now(), lock) {
        Ok(all) => Some(all.into_iter().filter(|l| l.pid == super::me()).collect()),
        Err(e) => {
            marspot::lx_warn!("accounts.leases_unread", &e.to_string());
            None
        }
    }
}

/// Make the app's helper leases of `pool` (session 0) match `entries`.
fn apply_tally(pool: Pool, entries: &[Entry], lock: &FileLock) {
    let (Some(d), Some(own)) = (super::dir(), own(lock)) else { return };
    let agent = super::agent_of(pool);
    let mut have: Vec<&Lease> = own.iter().filter(|l| l.agent == agent && l.session == 0).collect();
    let mut add = Vec::new();
    for (n, c, at, hours) in entries {
        match have.iter().position(|l| l.profile == *n && l.class == *c && l.at == *at && l.hours == *hours) {
            Some(i) => {
                have.swap_remove(i);
            }
            None => add.push((*n, *c, *at, *hours)),
        }
    }
    for (n, c, at, hours) in add {
        write(d, super::app_lease(agent, n, c, 0, at, hours));
    }
    for l in have {
        if let Err(e) = lease::remove(d, &l.name) {
            marspot::lx_warn!("accounts.lease_remove_failed", &format!("{}: {e}", l.name));
        }
    }
}

/// Replace the app's lease of pane `sid`, if any, with one on its new account.
fn apply_move((sid, to, class, at): Move, lock: &FileLock) {
    let (Some(d), Some(own)) = (super::dir(), own(lock)) else { return };
    write(d, super::app_lease(Agent::Claude, to, class, sid, at, None));
    for l in own.iter().filter(|l| l.agent == Agent::Claude && l.session == sid) {
        if let Err(e) = lease::remove(d, &l.name) {
            marspot::lx_warn!("accounts.lease_remove_failed", &format!("{}: {e}", l.name));
        }
    }
}

/// Write lease `l` and its line in the day's facts: `placed` for a
/// helper, `moved` for a pane.
fn write(d: &marspot_accounts::Dir, l: Option<Lease>) {
    let Some(l) = l else { return };
    let kind = if l.session == 0 { "placed" } else { "moved" };
    let line = facts::Line { at: l.at, kind: kind.into(), holder: l.holder.word(), profile: Some(l.profile), model: None, session: l.session, detail: String::new() };
    let agent = l.agent;
    if let Err(e) = lease::write(d, l) {
        marspot::lx_warn!("accounts.lease_write_failed", &e.to_string());
        return;
    }
    if let Err(e) = facts::append(d, agent, facts::Weight::Fact, &line) {
        marspot::lx_warn!("accounts.fact_write_failed", &e.to_string());
    }
}

/// What a test waits on: the thread waiting for the pick lock, and the
/// passes it finished.
#[cfg(test)]
pub(super) mod hooks {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    static WAITING: AtomicBool = AtomicBool::new(false);
    static PASSES: AtomicU64 = AtomicU64::new(0);

    pub(super) fn waiting(on: bool) {
        WAITING.store(on, Ordering::SeqCst);
    }

    pub(super) fn pass_done() {
        PASSES.fetch_add(1, Ordering::SeqCst);
    }

    pub(in crate::plugins) fn is_waiting() -> bool {
        WAITING.load(Ordering::SeqCst)
    }

    pub(in crate::plugins) fn passes() -> u64 {
        PASSES.load(Ordering::SeqCst)
    }
}
