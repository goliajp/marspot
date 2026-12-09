//! The app's side of the accounts directory it shares with every other
//! marspot process.
//!
//! The app keeps choosing as before: its own placements are the helper
//! tally (`Placed`), its own panes are in its views.  The directory adds
//! two things.  What other processes hold there (`foreign`) is counted as
//! load the app cannot move: in the tally's counts for a helper's
//! choice, and on the accounts of the planner's view.  And what the app
//! places is written there for the others: each entry of the tally is a
//! lease that stops counting when the entry would expire, and each pane
//! moved to another account is a lease for the same span, by which time
//! the shared readings hold its use.  With no other process writing
//! leases the app's choices are what they were.
//!
//! A helper's start picks under the directory's lock and writes its
//! lease before letting go, never on the main loop.  The main loop
//! never waits on the lock or the disk and never makes the directory:
//! its changes go to a writer thread, and it reads the other
//! processes' leases from the copy the last scan or helper start took.

use std::sync::OnceLock;

use marspot_accounts::{Agent, Dir, FileLock, Lease, ModelClass, lease};

use super::Pool;
use crate::host::published::Published;
use crate::plugins::allocation::{Class, RHO0};

#[path = "helper_leases_writer.rs"]
mod writer;
pub(in crate::plugins) use writer::{mirror, moved, refused};
#[path = "helper_leases_export.rs"]
mod export;
pub(in crate::plugins) use export::on_scan;

/// The other processes' leases as last read.
static FOREIGN: Published<Vec<Lease>> = Published::new();

/// The shared directory once looked for; `None` inside where it cannot
/// be (no `HOME`, a directory that cannot be made): then the app
/// shares nothing and counts no one else, as it did before.
static DIR: OnceLock<Option<Dir>> = OnceLock::new();

/// The thread the directory was looked for on, for a test.
#[cfg(test)]
static MADE_ON: OnceLock<Option<String>> = OnceLock::new();

/// The shared directory, made on first use.  Only the writer's, the
/// scan's, the usage collector's and a pick's threads call it: making
/// it may wait on a disk.
pub(in crate::plugins) fn dir() -> Option<&'static Dir> {
    DIR.get_or_init(|| {
        #[cfg(test)]
        MADE_ON.get_or_init(|| std::thread::current().name().map(String::from));
        marspot_accounts::set_warn(|tag, detail| marspot::lx_warn!("accounts.warn", &format!("{tag}: {detail}")));
        let d = located()?;
        match d.create() {
            Ok(()) => Some(d),
            Err(e) => {
                marspot::lx_warn!("accounts.dir_failed", &format!("{}: {e}", d.root().display()));
                None
            }
        }
    })
    .as_ref()
}

/// Whether the directory was looked for and could not be made; false
/// before anyone looked.  Touches no file.
pub(super) fn known_missing() -> bool {
    matches!(DIR.get(), Some(None))
}

/// The app's own entries in the tally of `pool`, as they are now.
fn tally(pool: Pool) -> Vec<writer::Entry> {
    super::PLACED.get().map(|all| all[pool as usize].leased()).unwrap_or_default()
}

#[cfg(not(test))]
fn located() -> Option<Dir> {
    Dir::from_env()
}

/// Each test process its own directory: tests run side by side, and one
/// test's leases would be another's foreign load.
#[cfg(test)]
fn located() -> Option<Dir> {
    let base = std::env::var_os("MARSPOT_STATE_DIR").map_or_else(std::env::temp_dir, std::path::PathBuf::from);
    Some(Dir::at(base.join(format!("accounts-test-{}", std::process::id()))))
}

pub(super) fn me() -> i32 {
    std::process::id() as i32
}

pub(super) fn agent_of(pool: Pool) -> Agent {
    match pool {
        Pool::Claude => Agent::Claude,
        Pool::Codex => Agent::Codex,
        Pool::Kimi => Agent::Kimi,
    }
}

/// Take the pick lock and sweep the leases that no longer count; then
/// keep the other processes' as `foreign`.  `Ok(None)` without a
/// directory; `Err` with why no account can be picked now.
pub(in crate::plugins) fn pick_lock() -> Result<Option<FileLock>, String> {
    let Some(d) = dir() else { return Ok(None) };
    let lock = FileLock::pick(d).map_err(|e| e.to_string())?;
    let all = lease::sweep(d, marspot_accounts::unix_now(), &lock).map_err(|e| e.to_string())?;
    keep_foreign(all);
    Ok(Some(lock))
}

/// Read the leases that count without the lock, for a scan.
pub(super) fn refresh() {
    let Some(d) = dir() else { return };
    match lease::live(d, marspot_accounts::unix_now()) {
        Ok(all) => keep_foreign(all),
        Err(e) => marspot::lx_warn!("accounts.leases_unread", &e.to_string()),
    }
}

fn keep_foreign(all: Vec<Lease>) {
    let me = me();
    FOREIGN.publish(all.into_iter().filter(|l| l.pid != me).collect());
}

/// The other processes' leases of one pool, as the tally takes them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::plugins) struct Foreign {
    /// Every lease, counted as one placed each.
    pub all: Vec<(u8, Class, u32)>,
    /// Those of work that runs until it is ended: weighed as panes.
    pub sessions: Vec<(u8, Class, u32)>,
    /// What those of work of a known length use in all, weeks.
    pub held: Vec<(u8, Class, f64)>,
}

/// The other processes' leases of `pool`, as the tally counts helpers.
pub(in crate::plugins) fn foreign_counts(pool: Pool) -> Foreign {
    let Some(all) = FOREIGN.get() else { return Foreign::default() };
    let agent = agent_of(pool);
    Foreign { all: marspot_accounts::placed_of(agent, &all), sessions: marspot_accounts::sessions_of(agent, &all), held: marspot_accounts::held_of(agent, &all) }
}

/// The other processes' Claude leases as load on each account: account,
/// restricted speed, other speed (weeks an hour).
pub(in crate::plugins) fn fixed_loads() -> Vec<(u8, f64, f64)> {
    let Some(all) = FOREIGN.get() else { return Vec::new() };
    let mut out: Vec<(u8, f64, f64)> = Vec::new();
    for l in all.iter().filter(|l| l.agent == Agent::Claude) {
        let (f, n) = if l.class == ModelClass::Restricted { (l.rate, 0.0) } else { (0.0, l.rate) };
        match out.iter_mut().find(|x| x.0 == l.profile) {
            Some(x) => {
                x.1 += f;
                x.2 += n;
            }
            None => out.push((l.profile, f, n)),
        }
    }
    marspot_sort::by_key(&mut out, |x| x.0);
    out
}

/// One of the app's leases: it lives with this process and stops
/// counting after `SHOWN_WITHIN_S`, when the readings hold its use;
/// `hours` where the work's length is known.
pub(super) fn app_lease(agent: Agent, profile: u8, class: Class, session: u64, at: i64, hours: Option<f64>) -> Option<Lease> {
    Some(Lease {
        agent,
        profile,
        class,
        model: None,
        rate: RHO0,
        pid: me(),
        proc_start: marspot_accounts::lstart(me())?,
        holder: marspot_accounts::Holder::App,
        session,
        at,
        until: Some(at + super::placed_tally::SHOWN_WITHIN_S),
        hours,
        name: String::new(),
    })
}

/// Write the tally of `pool` now, under `lock`: a helper start's lease
/// is there before another process can pick.
pub(in crate::plugins) fn flush(pool: Pool, lock: &FileLock) {
    writer::flush(pool, lock);
}

#[cfg(test)]
#[path = "helper_leases_tests.rs"]
mod tests;
