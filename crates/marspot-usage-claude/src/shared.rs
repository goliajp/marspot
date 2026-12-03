//! The Claude readings of the accounts directory every marspot process
//! shares (`usage/claude.json`), read by whichever process takes them
//! up first.
//!
//! The app writes them after each of its own passes.  A process that
//! picks accounts without the app (the embed library) calls
//! [`poll_if_due`] when they are about to go stale: it takes
//! `usage/poll.lock` without waiting, looks again under the lock, and
//! only then reads every account once and writes the file.  A process
//! that finds the lock held leaves the reading to its holder, so two
//! processes never read in the same period.  The waits the endpoint
//! asks for are kept beside the readings, in `usage/claude-waits.json`,
//! where the app's own collector keeps them too.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use marspot_accounts::usage::{self, AccountUsage, Readings, STALE_S, WindowReading};
use marspot_accounts::{Agent, Dir, Error, FileLock};

use crate::auth::{Auth, LOOK_AGAIN_S, Look};
use crate::dirs::{ConfigDir, config_dirs};
use crate::endpoint::{Outcome, Skip, ask};
use crate::reading::Reading;
use crate::waits::Waits;

/// Readings are taken up this long before they go stale, so a pick
/// never finds them stale while a pass is due.
pub const MARGIN_S: i64 = 120;

/// The window of the Fable model, as the readings name it.
const FABLE_WINDOW: &str = "model:fable";

/// How long a pass may take.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// the keychain reads of one look at an account, together
    pub login: Duration,
    /// the whole pass: no account is started after it, and one started
    /// just before adds at most its curl call's own limit
    pub pass: Duration,
}

impl Limits {
    pub const DEFAULT: Limits = Limits { login: crate::login::KEYCHAIN_WITHIN, pass: Duration::from_secs(60) };
}

/// Lets the time before a second look go by; false when the caller is
/// closing and the pass is to end now.
pub type Wait<'a> = dyn FnMut(Duration) -> bool + 'a;

/// What [`poll_if_due`] did.
#[derive(Debug, PartialEq)]
pub enum Polled {
    /// The readings were not due: nothing was read.
    Fresh,
    /// Another process holds the poll lock and reads them.
    Held,
    /// Every account was read once and the file written; how many
    /// accounts it holds.
    Read(usize),
}

/// When readings written at `read_at` are due a pass.
pub fn due_at(read_at: i64) -> i64 {
    read_at + STALE_S - MARGIN_S
}

/// When the readings in `dir` are due a pass; `i64::MIN` (now) when
/// there are none.
pub fn next_due(dir: &Dir) -> Result<i64, Error> {
    Ok(usage::read(dir, Agent::Claude)?.map_or(i64::MIN, |r| due_at(r.read_at)))
}

/// Read every account under `home` once and write the readings, unless
/// they are not due at `now` or another process is reading them.  `wait`
/// is [`pass`]'s.
pub fn poll_if_due(dir: &Dir, home: &Path, now: i64, wait: &mut Wait) -> Result<Polled, Error> {
    poll_if_due_within(dir, home, now, Limits::DEFAULT, wait)
}

/// [`poll_if_due`], the pass held to `limits`: the poll lock is held
/// no longer than the pass.
pub fn poll_if_due_within(dir: &Dir, home: &Path, now: i64, limits: Limits, wait: &mut Wait) -> Result<Polled, Error> {
    if now < next_due(dir)? {
        return Ok(Polled::Fresh);
    }
    let Some(_lock) = FileLock::poll(dir)? else { return Ok(Polled::Held) };
    // whoever held the lock a moment ago may have written them
    let before = usage::read(dir, Agent::Claude)?;
    if before.as_ref().is_some_and(|r| now < due_at(r.read_at)) {
        return Ok(Polled::Fresh);
    }
    let r = pass(home, &waits_file(dir), before.as_ref(), now, limits, wait);
    usage::write(dir, &r)?;
    Ok(Polled::Read(r.accounts.len()))
}

/// Until when the endpoint said to stay away from each account, for
/// every process that reads it.
pub fn waits_file(dir: &Dir) -> PathBuf {
    dir.usage(Agent::Claude).with_file_name("claude-waits.json")
}

/// One read of every account under `home`, as readings.  An account
/// that could not be read, or was not reached within the pass's limit,
/// keeps its row in `before` with its old time, and is shut when its
/// login is gone ([`Auth`]): refused twice, or twice not found stored.
/// One never read has no row, and is not shut for having no login.
/// What one look found, and this pass has no time to look at again, is
/// kept in the row: the next pass, whichever process makes it, is the
/// second look.
pub fn pass(home: &Path, waits_file: &Path, before: Option<&Readings>, now: i64, limits: Limits, wait: &mut Wait) -> Readings {
    let started = Instant::now();
    let until = started + limits.pass;
    let mut waits = Waits::load(waits_file);
    waits.prune(now);
    let kept = |dir: &ConfigDir| before?.accounts.iter().find(|a| a.profile == dir.profile).cloned();
    let mut accounts: Vec<AccountUsage> = Vec::new();
    let mut doubted: Vec<(ConfigDir, Duration)> = Vec::new();
    for dir in config_dirs(home) {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            accounts.extend(kept(&dir));
            continue;
        }
        let row = match ask(&dir, home, &waits, now, left.min(limits.login)).got {
            Ok(Outcome::Read(r)) => row_of(dir.profile, &r),
            got => {
                if let Ok(Outcome::Wait(until)) = got {
                    waits.wait(&dir.email, until);
                }
                let after = started.elapsed();
                let mut row = kept(&dir);
                let known = row.as_mut().map(|r| looked(r, &got, now + after.as_secs() as i64));
                if known.is_some_and(|k| k.look_again_at(now).is_some()) {
                    doubted.push((dir, after));
                }
                row
            }
        };
        accounts.extend(row);
    }
    for (dir, after) in doubted {
        let due = after + Duration::from_secs(LOOK_AGAIN_S as u64);
        // no time for it in this pass: the next one looks
        if due >= limits.pass {
            continue;
        }
        if !wait(due.saturating_sub(started.elapsed())) {
            break;
        }
        let left = until.saturating_duration_since(Instant::now());
        let Some(row) = accounts.iter_mut().find(|a| a.profile == dir.profile).filter(|_| !left.is_zero()) else { continue };
        look_again(&dir, home, &mut waits, now + after.as_secs() as i64 + LOOK_AGAIN_S, left.min(limits.login), row);
    }
    // on failure the next pass asks again sooner than it should, no worse
    let _ = waits.store(waits_file, now);
    Readings { agent: Agent::Claude, read_at: now, accounts }
}

/// What a look at `at` that read nothing makes of the login of `row`,
/// kept in the row.  A row already shut stays so until a read.
///
/// A token that has run out shuts nothing: it does so every few hours on
/// an account no CLI runs on, and a session started there renews it.
fn looked(row: &mut AccountUsage, got: &Result<Outcome, Skip>, at: i64) -> Auth {
    let look = match got {
        Ok(Outcome::AuthError { current, .. }) => Look::Refused { current: *current },
        // it was read once, which took a login
        Err(Skip::NoLogin) => Look::Missing { seen: row.read_at > 0 },
        Ok(Outcome::Read(_)) => Look::Taken,
        Ok(Outcome::Wait(_) | Outcome::Nothing) | Err(Skip::Unreadable | Skip::Expired | Skip::Waiting(_)) => Look::Silent,
    };
    let known = match (row.open, row.refused_at, row.missed_at) {
        (false, ..) => Auth::LoggedOut,
        (true, Some(since), missed) => Auth::Doubted { since, missed },
        (true, None, Some(at)) => Auth::Missed { at },
        (true, None, None) => Auth::Ok,
    };
    let auth = known.after(look, at);
    row.open = auth != Auth::LoggedOut;
    (row.refused_at, row.missed_at) = match auth {
        Auth::Doubted { since, missed } => (Some(since), missed),
        Auth::Missed { at } => (None, Some(at)),
        Auth::Ok | Auth::LoggedOut => (None, None),
    };
    auth
}

/// The second look at the login of `row`, at `at`.
fn look_again(dir: &ConfigDir, home: &Path, waits: &mut Waits, at: i64, within: Duration, row: &mut AccountUsage) {
    match ask(dir, home, waits, at, within).got {
        Ok(Outcome::Read(r)) => {
            if let Some(read) = row_of(dir.profile, &r) {
                *row = read;
            }
        }
        got => {
            if let Ok(Outcome::Wait(until)) = got {
                waits.wait(&dir.email, until);
            }
            looked(row, &got, at);
        }
    }
}

/// Account `profile`'s row from one read: the week, and Fable's cap
/// when the read has one.  None without a week, which a pick cannot
/// place by.
pub fn row_of(profile: u8, r: &Reading) -> Option<AccountUsage> {
    let week = r.seven_day.as_ref()?;
    let fable = r.models.iter().find(|m| marspot_agent::quota::room::same_model("fable", &m.label.to_ascii_lowercase()));
    let full = |u: f64| u >= 1.0;
    let refused = r.limit_reached
        || r.five_hour.as_ref().is_some_and(|w| full(w.util))
        || full(week.util)
        || r.models.iter().any(|m| full(m.window.util));
    let mut windows = vec![WindowReading { name: "week".into(), used: week.util.clamp(0.0, 10.0), resets_at: week.reset }];
    if let Some(f) = fable {
        windows.push(WindowReading { name: FABLE_WINDOW.into(), used: f.window.util.clamp(0.0, 10.0), resets_at: f.window.reset.or(week.reset) });
    }
    Some(AccountUsage { profile, label: format!("P{profile}"), open: !refused, read_at: week.seen, windows, refused_at: None, missed_at: None })
}

#[cfg(test)]
#[path = "shared_tests.rs"]
mod tests;
