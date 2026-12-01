//! The thread that writes the app's leases for the main loop.
//!
//! Producers never wait: the tally of each pool is kept as its latest
//! state only, and moves queue up to `MOVES_CAP`, the oldest dropped
//! past it.  The thread sleeps on a condition variable while nothing is
//! pending and wakes for nothing else.

use std::sync::{Condvar, Mutex, OnceLock};

use marspot_accounts::{Agent, FileLock, Lease, facts, lease};

use super::super::Pool;
use crate::plugins::allocation::Class;

/// Moves waiting at most; a burst past it keeps the newest.
const MOVES_CAP: usize = 64;

/// A tally entry: account, class, when it was placed.
pub(in crate::plugins) type Entry = (u8, Class, i64);

#[derive(Default)]
struct Pending {
    tallies: [Option<Vec<Entry>>; 3],
    /// Pane moved, account, class, when.
    moves: Vec<(u64, u8, Class, i64)>,
    /// Refusals to append to the day's Claude facts.
    refusals: Vec<facts::Line>,
}

static PENDING: Mutex<Pending> = Mutex::new(Pending { tallies: [None, None, None], moves: Vec::new(), refusals: Vec::new() });
static WAKE: Condvar = Condvar::new();

fn pending() -> std::sync::MutexGuard<'static, Pending> {
    PENDING.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        let spawned = std::thread::Builder::new().name("accounts-leases".into()).spawn(run);
        if let Err(e) = spawned {
            marspot::lx_warn!("accounts.writer_failed", &e.to_string());
        }
    });
}

/// The tally of `pool` is now `entries`.
pub(in crate::plugins) fn mirror(pool: Pool, entries: Vec<Entry>) {
    if super::dir().is_none() {
        return;
    }
    pending().tallies[pool as usize] = Some(entries);
    start();
    WAKE.notify_one();
}

/// Pane `sid` was sent to account `to` at `at`, running `class`.
pub(in crate::plugins) fn moved(sid: u64, to: u8, class: Class, at: i64) {
    if super::dir().is_none() {
        return;
    }
    {
        let mut p = pending();
        if p.moves.len() >= MOVES_CAP {
            p.moves.remove(0);
        }
        p.moves.push((sid, to, class, at));
    }
    start();
    WAKE.notify_one();
}

/// Pane `sid`'s account `profile` refused it (`what`) at `at`.
pub(in crate::plugins) fn refused(sid: u64, profile: u8, what: String, at: i64) {
    if super::dir().is_none() {
        return;
    }
    {
        let mut p = pending();
        if p.refusals.len() >= MOVES_CAP {
            p.refusals.remove(0);
        }
        p.refusals.push(facts::Line { at, kind: "refused".into(), holder: "app".into(), profile: Some(profile), model: None, session: sid, detail: what });
    }
    start();
    WAKE.notify_one();
}

fn run() {
    loop {
        let (tallies, moves, refusals) = {
            let mut p = pending();
            while p.moves.is_empty() && p.refusals.is_empty() && p.tallies.iter().all(Option::is_none) {
                p = WAKE.wait(p).unwrap_or_else(std::sync::PoisonError::into_inner);
            }
            (std::mem::take(&mut p.tallies), std::mem::take(&mut p.moves), std::mem::take(&mut p.refusals))
        };
        let Some(d) = super::dir() else { continue };
        for line in &refusals {
            if let Err(e) = facts::append(d, Agent::Claude, facts::Weight::Fact, line) {
                marspot::lx_warn!("accounts.fact_write_failed", &e.to_string());
            }
        }
        if moves.is_empty() && tallies.iter().all(Option::is_none) {
            continue;
        }
        let lock = match FileLock::pick(d) {
            Ok(l) => l,
            Err(e) => {
                // the next change brings the tally again; these moves' leases are not written
                marspot::lx_warn!("accounts.lease_write_skipped", &format!("{e}; {} moves", moves.len()));
                continue;
            }
        };
        for (i, t) in tallies.into_iter().enumerate() {
            if let Some(entries) = t {
                apply_tally(POOLS[i], &entries, &lock);
            }
        }
        for m in moves {
            apply_move(m, &lock);
        }
    }
}

const POOLS: [Pool; 3] = [Pool::Claude, Pool::Codex, Pool::Kimi];

/// The pending tally of `pool`, written now under `lock`.
pub(super) fn flush(pool: Pool, lock: &FileLock) {
    let taken = pending().tallies[pool as usize].take();
    if let Some(entries) = taken {
        apply_tally(pool, &entries, lock);
    }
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
    for (n, c, at) in entries {
        match have.iter().position(|l| l.profile == *n && l.class == *c && l.at == *at) {
            Some(i) => {
                have.swap_remove(i);
            }
            None => add.push((*n, *c, *at)),
        }
    }
    for (n, c, at) in add {
        write(d, super::app_lease(agent, n, c, 0, at));
    }
    for l in have {
        if let Err(e) = lease::remove(d, &l.name) {
            marspot::lx_warn!("accounts.lease_remove_failed", &format!("{}: {e}", l.name));
        }
    }
}

/// Replace the app's lease of pane `sid`, if any, with one on its new account.
fn apply_move((sid, to, class, at): (u64, u8, Class, i64), lock: &FileLock) {
    let (Some(d), Some(own)) = (super::dir(), own(lock)) else { return };
    write(d, super::app_lease(Agent::Claude, to, class, sid, at));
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
