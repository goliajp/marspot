//! Picking an account under the lock, and moving a lease to another.
//!
//! The protocol: take `pick.lock`; read every lease that counts (and
//! remove the ones that do not); read the agent's readings; leave out
//! the accounts whose room the leases on them already take (`fits`);
//! let the placement for helpers (`quota::helper::place`) choose among
//! the rest, with every lease already in the directory counted as a
//! session placed on its account; write the new lease; let go of the
//! lock.  A named model is
//! never swapped for another: where no account takes it, the answer is
//! `Error::NoAccount` with each account's readings.

use marspot_agent::quota::choose::{HELPER_LAST_H, Mover};
use marspot_agent::quota::{EPS, RHO0};
use marspot_agent::quota::helper::{Placement, Scene, place};

use crate::facts::{self, Line, Weight};
use crate::lease::{self, Holder, Lease};
use crate::scene::{self, class_of, quant};
use crate::{Agent, Dir, Error, FileLock, ModelClass, live, usage};

/// Which account a session is to run on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// The one the placement picks.
    Auto,
    /// This profile, as the caller asked: refused when its fresh
    /// readings leave it no room.
    Profile(u8),
    /// This profile, whatever room is left: a session already running
    /// there, attached to again or resumed on its conversation.
    Keep(u8),
}

/// What a pick is asked.
#[derive(Clone, Debug, PartialEq)]
pub struct Spec {
    pub agent: Agent,
    /// As the readings label its window (`fable-5-2`); never swapped.
    pub model: Option<String>,
    pub choice: Choice,
    /// `None`: restricted where the readings list a window of `model`'s own.
    pub class: Option<ModelClass>,
    pub holder: Holder,
    /// The process the lease lives with: for a hosted session its L3,
    /// which outlives a host restart.
    pub pid: i32,
    pub session: u64,
    /// When the lease stops counting though its holder lives.
    pub until: Option<i64>,
    /// Only these profiles; `None` for every one the readings cover.
    pub among: Option<Vec<u8>>,
}

/// The leases of `agent` in `leases`, as `place` counts them.
pub fn placed_of(agent: Agent, leases: &[Lease]) -> Vec<(u8, ModelClass, u32)> {
    let mut out: Vec<(u8, ModelClass, u32)> = Vec::new();
    for l in leases.iter().filter(|l| l.agent == agent) {
        match out.iter_mut().find(|(p, c, _)| *p == l.profile && *c == l.class) {
            Some((_, _, n)) => *n += 1,
            None => out.push((l.profile, l.class, 1)),
        }
    }
    out
}

/// The leases of `agent` in `leases` of work that runs until it is
/// ended, as [`placed_of`] counts them: what is weighed as sessions.
pub fn sessions_of(agent: Agent, leases: &[Lease]) -> Vec<(u8, ModelClass, u32)> {
    let open: Vec<Lease> = leases.iter().filter(|l| l.hours.is_none()).cloned().collect();
    placed_of(agent, &open)
}

/// What the leases of `agent` in `leases` of work of a known length use
/// in all, weeks of the account, per account and class.
pub fn held_of(agent: Agent, leases: &[Lease]) -> Vec<(u8, ModelClass, f64)> {
    let mut out: Vec<(u8, ModelClass, f64)> = Vec::new();
    for l in leases.iter().filter(|l| l.agent == agent) {
        let Some(h) = l.hours else { continue };
        match out.iter_mut().find(|(p, c, _)| *p == l.profile && *c == l.class) {
            Some((_, _, u)) => *u += l.rate * h,
            None => out.push((l.profile, l.class, l.rate * h)),
        }
    }
    out
}

/// Pick an account for `spec` and write its lease, under the lock.
pub fn pick_account(dir: &Dir, spec: &Spec) -> Result<Lease, Error> {
    dir.create()?;
    let lock = FileLock::pick(dir)?;
    let now = crate::unix_now();
    let leases = lease::sweep(dir, now, &lock)?;
    pick_locked(dir, spec, &leases, now, &lock)
}

/// `pick_account` for a caller that holds the lock and has swept the
/// leases that count (`leases`) itself.
pub fn pick_locked(dir: &Dir, spec: &Spec, leases: &[Lease], now: i64, _held: &FileLock) -> Result<Lease, Error> {
    let proc_start = live::lstart(spec.pid).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, format!("no process {}", spec.pid)))?;
    let readings = usage::read(dir, spec.agent)?;
    let model = spec.model.as_deref();
    let class = spec.class.unwrap_or_else(|| readings.as_ref().map_or(ModelClass::Plain, |r| class_of(r, model)));
    let no_account = || {
        let per_account = readings.as_ref().map(|r| scene::readings_of(r, leases, model, now)).unwrap_or_default();
        note(dir, spec, Weight::Plan, "no_account", None, now);
        Error::NoAccount { agent: spec.agent, model: spec.model.clone(), per_account }
    };
    let profile = match spec.choice {
        Choice::Keep(n) => n,
        Choice::Profile(n) if readings.as_ref().is_none_or(|r| room_on(spec, r, n, class, leases, now)) => n,
        Choice::Profile(_) => return Err(no_account()),
        Choice::Auto => readings.as_ref().and_then(|r| choose(spec, r, class, leases, now)).ok_or_else(no_account)?,
    };
    let l = Lease {
        agent: spec.agent,
        profile,
        class,
        model: spec.model.clone(),
        rate: RHO0,
        pid: spec.pid,
        proc_start,
        holder: spec.holder.clone(),
        session: spec.session,
        at: now,
        until: spec.until,
        hours: None,
        name: String::new(),
    };
    let l = lease::write(dir, l)?;
    note(dir, spec, Weight::Fact, "placed", Some(profile), now);
    Ok(l)
}

/// Whether account `q` still has room for one more session of `class`
/// for `HELPER_LAST_H` once the leases on it (`leases`, every one of
/// this agent) have used theirs: what each uses over that horizon, or
/// over its own length where that is shorter, comes off what the
/// readings leave, on the week and, for a restricted session, on the
/// model's own window.
pub fn fits(q: &marspot_agent::quota::Quant, class: ModelClass, agent: Agent, leases: &[Lease]) -> bool {
    let h = HELPER_LAST_H;
    let on = leases.iter().filter(|l| l.agent == agent && l.profile == q.id);
    let (all, restricted) = on.fold((0.0, 0.0), |(a, r), l| {
        let used = l.use_within(h);
        (a + used, if l.class == ModelClass::Restricted { r + used } else { r })
    });
    let need = RHO0 * h;
    let week_ok = q.r - all >= need - EPS;
    week_ok && (class == ModelClass::Plain || q.phi() - restricted >= need - EPS)
}

/// Whether account `n` takes one more session of `class`: an account
/// the readings do not list, or list with a stale reading, says
/// nothing against it.
fn room_on(spec: &Spec, r: &usage::Readings, n: u8, class: ModelClass, leases: &[Lease], now: i64) -> bool {
    let Some(a) = r.accounts.iter().find(|a| a.profile == n && !a.stale(now)) else { return true };
    let q = quant(spec.agent, a, spec.model.as_deref(), now);
    q.open && fits(&q, class, spec.agent, leases)
}

/// The placement's choice among the fresh accounts of `r` with room.
fn choose(spec: &Spec, r: &usage::Readings, class: ModelClass, leases: &[Lease], now: i64) -> Option<u8> {
    let model = spec.model.as_deref();
    let accounts: Vec<_> = r
        .accounts
        .iter()
        .filter(|a| spec.among.as_ref().is_none_or(|ok| ok.contains(&a.profile)) && !a.stale(now))
        .map(|a| quant(spec.agent, a, model, now))
        .filter(|q| fits(q, class, spec.agent, leases))
        .collect();
    let scene = Scene { loads: vec![Default::default(); accounts.len()], accounts, b_f: 0.0, b_n: 0.0, kappa: scene::kappa(spec.agent), shown: None };
    let mover = Mover { class, rate: RHO0, tokens: None, fable: None };
    match place(&scene, mover, None, &placed_of(spec.agent, leases)) {
        Placement::To(n, _) | Placement::HeldBack(n, _) => Some(n),
        Placement::Nowhere => None,
    }
}

fn note(dir: &Dir, spec: &Spec, weight: Weight, kind: &str, profile: Option<u8>, now: i64) {
    let line = Line { at: now, kind: kind.into(), holder: spec.holder.word(), profile, model: spec.model.clone(), session: spec.session, detail: String::new() };
    // the fact log is a record of what happened, not part of the pick
    let _ = facts::append(dir, spec.agent, weight, &line);
}

/// Move `old` to account `to` under the lock: the new lease is written
/// before the old one goes, so the session is never counted nowhere.
pub fn replace(dir: &Dir, old: &Lease, to: u8) -> Result<Lease, Error> {
    let _lock = FileLock::pick(dir)?;
    let now = crate::unix_now();
    let l = lease::write(dir, Lease { profile: to, at: now, name: String::new(), ..old.clone() })?;
    lease::remove(dir, &old.name)?;
    let line = Line { at: now, kind: "moved".into(), holder: old.holder.word(), profile: Some(to), model: old.model.clone(), session: old.session, detail: format!("from=P{}", old.profile) };
    let _ = facts::append(dir, old.agent, Weight::Fact, &line);
    Ok(l)
}

/// Hand `old` to process `pid` under the lock: the lease is written
/// again with that process's start time before the old one goes.  A
/// host picks before the process that will hold the session exists.
pub fn rehold(dir: &Dir, old: &Lease, pid: i32) -> Result<Lease, Error> {
    let _lock = FileLock::pick(dir)?;
    let proc_start = live::lstart(pid).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, format!("no process {pid}")))?;
    let l = lease::write(dir, Lease { pid, proc_start, name: String::new(), ..old.clone() })?;
    lease::remove(dir, &old.name)?;
    Ok(l)
}

/// Give back every lease `holder` has for `session` held by one of
/// `pids`, counting or not; how many there were.  Two processes of the
/// same holder may number their sessions alike, so the holder and the
/// session alone do not say whose a lease is.  Files of a newer format
/// are left alone.
pub fn release_session(dir: &Dir, holder: &Holder, session: u64, pids: &[i32]) -> Result<usize, Error> {
    let mut n = 0;
    for (name, p) in lease::read_all(dir)? {
        if let lease::Parsed::Lease(l) = p
            && l.holder == *holder
            && l.session == session
            && pids.contains(&l.pid)
        {
            release(dir, &Lease { name, ..l })?;
            n += 1;
        }
    }
    Ok(n)
}

/// Give `l` back: its session ended.
pub fn release(dir: &Dir, l: &Lease) -> Result<(), Error> {
    lease::remove(dir, &l.name)?;
    let line = Line { at: crate::unix_now(), kind: "released".into(), holder: l.holder.word(), profile: Some(l.profile), model: l.model.clone(), session: l.session, detail: String::new() };
    let _ = facts::append(dir, l.agent, Weight::Fact, &line);
    Ok(())
}

#[cfg(test)]
#[path = "pick_tests.rs"]
mod tests;
