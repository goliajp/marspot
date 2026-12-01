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
//! asks for are kept beside the readings, in `usage/claude-waits.json`.

use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use marspot_accounts::usage::{self, AccountUsage, Readings, STALE_S, WindowReading};
use marspot_accounts::{Agent, Dir, Error, FileLock};

use crate::dirs::{ConfigDir, config_dirs};
use crate::endpoint::{Outcome, Skip, ask};
use crate::reading::Reading;
use crate::waits::Waits;

/// Readings are taken up this long before they go stale, so a pick
/// never finds them stale while a pass is due.
pub const MARGIN_S: i64 = 120;

/// The window of the Fable model, as the readings name it.
const FABLE_WINDOW: &str = "model:fable";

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
/// they are not due at `now` or another process is reading them.
pub fn poll_if_due(dir: &Dir, home: &Path, now: i64) -> Result<Polled, Error> {
    if now < next_due(dir)? {
        return Ok(Polled::Fresh);
    }
    let Some(_lock) = FileLock::poll(dir)? else { return Ok(Polled::Held) };
    // whoever held the lock a moment ago may have written them
    let before = usage::read(dir, Agent::Claude)?;
    if before.as_ref().is_some_and(|r| now < due_at(r.read_at)) {
        return Ok(Polled::Fresh);
    }
    let r = pass(home, &waits_file(dir), before.as_ref(), now);
    usage::write(dir, &r)?;
    Ok(Polled::Read(r.accounts.len()))
}

fn waits_file(dir: &Dir) -> PathBuf {
    dir.usage(Agent::Claude).with_file_name("claude-waits.json")
}

/// One read of every account under `home`, as readings.  An account
/// that could not be read keeps its row in `before`, with its old
/// time, and is shut when its login is missing, expired or refused.
pub fn pass(home: &Path, waits_file: &Path, before: Option<&Readings>, now: i64) -> Readings {
    let mut waits = Waits::parse(&std::fs::read_to_string(waits_file).unwrap_or_default());
    let had = waits.to_json();
    waits.prune(now);
    let kept = |dir: &ConfigDir, open: Option<bool>| {
        let mut row = before?.accounts.iter().find(|a| a.profile == dir.profile)?.clone();
        row.open = open.unwrap_or(row.open);
        Some(row)
    };
    let mut accounts = Vec::new();
    for dir in config_dirs(home) {
        let row = match ask(&dir, home, &waits, now).got {
            Ok(Outcome::Read(r)) => row_of(dir.profile, &r),
            Ok(Outcome::Wait(until)) => {
                waits.wait(&dir.email, until);
                kept(&dir, None)
            }
            Ok(Outcome::AuthError) | Err(Skip::NoLogin | Skip::Expired) => kept(&dir, Some(false)),
            Ok(Outcome::Nothing) | Err(Skip::Waiting(_)) => kept(&dir, None),
        };
        accounts.extend(row);
    }
    if waits.to_json() != had {
        // the next pass asks again sooner than it should, no worse
        let _ = write_private(waits_file, &waits.to_json());
    }
    Readings { agent: Agent::Claude, read_at: now, accounts }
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
    Some(AccountUsage { profile, label: format!("P{profile}"), open: !refused, read_at: week.seen, windows })
}

/// Replace `path` with `body`, readable by this user only: it names
/// the accounts.
fn write_private(path: &Path, body: &str) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    f.write_all(body.as_bytes())?;
    drop(f);
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
#[path = "shared_tests.rs"]
mod tests;
