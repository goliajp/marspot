//! Claude accounts: one per config directory, read from the usage
//! endpoint the CLI's own `/usage` screen calls, into the feed's rows.
//! Finding the directories and their logins and asking the endpoint is
//! `marspot_usage_claude`'s; what a pass keeps of each answer is here.

use std::path::{Path, PathBuf};

use super::feed::{Account, ReadState, Renew};

pub(super) use marspot_usage_claude::dirs::ConfigDir;
pub(super) use marspot_usage_claude::endpoint::{Outcome, outcome_with};
pub(in crate::plugins) use marspot_usage_claude::login::Login;
pub(super) use marspot_usage_claude::login::read_login_within;
use marspot_usage_claude::login::KEYCHAIN_WITHIN;
pub(super) use marspot_usage_claude::waits::Waits;
use marspot_usage_claude::dirs::config_dirs;
use marspot_usage_claude::endpoint::{Skip, ask};

#[cfg(test)]
pub(super) use marspot_usage_claude::endpoint::outcome;
#[cfg(test)]
use marspot_usage_claude::{dirs::account_id_in, endpoint::parse_usage, http::Response, login::with_keychain, reading::Window};

/// Take what one request came to.  A refusal or an error leaves every
/// number and its `collected_at` as the last good read left them.
pub(super) fn apply(account: &mut Account, waits: &mut Waits, outcome: Outcome, now: i64) {
    account.read = match &outcome {
        Outcome::Read(_) => ReadState::Ok,
        Outcome::Wait(until) => ReadState::RateLimited(*until),
        Outcome::AuthError => ReadState::AuthFailed,
        Outcome::Nothing => ReadState::Unreachable,
    };
    match outcome {
        Outcome::Read(reading) => {
            // the endpoint lists the session window exactly while the
            // account is held to it: one it left out is not carried
            if reading.five_hour.is_none() {
                account.five_hour = None;
            }
            account.absorb(reading, now)
        }
        Outcome::Wait(until) => waits.wait(&account.email, until),
        Outcome::AuthError => account.auth_error = true,
        Outcome::Nothing => {}
    }
}


/// Ask the endpoint about one account, unless there is no login, it has
/// run out or the endpoint said to stay away: then why not.
fn poll(dir: &ConfigDir, home: &Path, account: &mut Account, waits: &Waits, now: i64) -> Result<Outcome, ReadState> {
    let asked = ask(dir, home, waits, now, KEYCHAIN_WITHIN);
    if let Some(login) = asked.login {
        if let Some(tier) = login.tier {
            account.tier = tier;
        }
        account.login.access_expires_at = login.expires_at;
    }
    asked.got.map_err(|skip| match skip {
        Skip::NoLogin => ReadState::AuthFailed,
        Skip::Expired => ReadState::TokenExpired(Renew::Pending),
        Skip::Waiting(until) => ReadState::RateLimited(until),
    })
}

/// Which of the held accounts is the one logged in at `dir`: by the
/// provider's id, then by address, then, for a row that came back
/// without an address (its address file was lost, or another version
/// wrote the feed), by name.
pub(super) fn held_for(held: &[Account], dir: &ConfigDir) -> Option<usize> {
    let by_id = |a: &Account| dir.account_id.is_some() && a.account_id == dir.account_id;
    held.iter()
        .position(by_id)
        .or_else(|| held.iter().position(|a| a.email == dir.email))
        .or_else(|| held.iter().position(|a| a.email.is_empty() && a.name == dir.name))
}

/// A held row takes the identity its config gives now: a row found by
/// id or by name may carry an old or empty address.
pub(super) fn adopt(account: &mut Account, dir: &ConfigDir) {
    account.name = dir.name.clone();
    account.email = dir.email.clone();
    account.account_id = dir.account_id.clone();
}

/// Where the endpoint's waits are kept: in the shared accounts
/// directory, so a process reading usage without the app keeps away
/// from an account the app was refused, and the other way round; beside
/// the app's own feed when there is no shared directory.
pub(super) fn waits_file(own_feed: &Path) -> PathBuf {
    match crate::plugins::claudecode::quota::helper_pick::leases::dir() {
        Some(d) => marspot_usage_claude::shared::waits_file(d),
        None => own_feed.with_file_name("claude-waits.json"),
    }
}

/// One pass over every Claude account under `home`.  `held` is what
/// earlier passes left; the result holds the accounts that still exist.
pub(super) fn pass(home: &Path, waits_file: &Path, held: Vec<Account>, now: i64) -> Vec<Account> {
    let (dirs, mut out) = read_usage(home, waits_file, held, now);
    // after every account's usage: a slow CLI holds up no reading, and
    // all of its calls together take at most one call's limit
    let cli = super::login_read::claude_cli(std::env::var_os("PATH").as_deref(), home);
    let until = std::time::Instant::now() + super::login_read::CLAUDE_WITHIN;
    for (dir, account) in dirs.iter().zip(out.iter_mut()) {
        super::login_read::claude(cli.as_deref(), &dir.path, home, &dir.name, &mut account.login, now, until);
    }
    out
}

/// The usage half of a pass: each config directory's account, in the
/// directories' order, asked for its usage.
pub(super) fn read_usage(home: &Path, waits_file: &Path, held: Vec<Account>, now: i64) -> (Vec<ConfigDir>, Vec<Account>) {
    let mut waits = Waits::load(waits_file);
    let before = waits.to_json();
    waits.prune(now);
    let mut held = held;
    let mut out = Vec::new();
    let dirs = config_dirs(home);
    for dir in &dirs {
        let mut account = match held_for(&held, dir) {
            Some(i) => held.swap_remove(i),
            None => Account::default(),
        };
        adopt(&mut account, dir);
        match poll(dir, home, &mut account, &waits, now) {
            Ok(outcome) => apply(&mut account, &mut waits, outcome, now),
            Err(state) => account.read = state,
        }
        account.expire(now);
        out.push(account);
    }
    if waits.to_json() != before {
        let _ = waits.save(waits_file);
    }
    (dirs, out)
}

#[cfg(test)]
#[path = "claude_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "claude_pass_tests.rs"]
mod pass_tests;
