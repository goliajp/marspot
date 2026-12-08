//! Claude accounts: one per config directory, read from the usage
//! endpoint the CLI's own `/usage` screen calls, into the feed's rows.
//! Finding the directories and their logins and asking the endpoint is
//! `marspot_usage_claude`'s; what a pass keeps of each answer is here.

use std::path::{Path, PathBuf};

use marspot_term::lx_info;

use super::auth::{self, Clock};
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
    match outcome {
        Outcome::Read(reading) => {
            account.read = ReadState::Ok;
            auth::taken(account, Some(200), now);
            // the endpoint lists the session window exactly while the
            // account is held to it: one it left out is not carried
            if reading.five_hour.is_none() {
                account.five_hour = None;
            }
            account.absorb(reading, now)
        }
        Outcome::Wait(until) => {
            auth::silent(account, now);
            account.read = ReadState::RateLimited(until);
            waits.wait(&account.email, until)
        }
        Outcome::AuthError { http, current } => auth::refused(account, Some(http), current, now),
        Outcome::Nothing => {
            auth::silent(account, now);
            account.read = ReadState::Unreachable
        }
    }
}

/// Ask the endpoint about one account, with the login stored now, and
/// keep what it says; or why it was not asked: there is no login, it
/// could not be read or has run out, or the endpoint said to stay away.
/// `cli` is asked before a login found missing closes the account.
fn poll(dir: &ConfigDir, home: &Path, account: &mut Account, waits: &mut Waits, now: i64, clock: &Clock, cli: Option<&Path>) {
    let asked = ask(dir, home, waits, now, KEYCHAIN_WITHIN);
    if let Some(login) = asked.login {
        if let Some(tier) = login.tier {
            account.tier = tier;
        }
        account.login.access_expires_at = login.expires_at;
        account.login.stored_at = Some(now);
    }
    match asked.got {
        // a refusal is dated when it came: the second look counts from it
        Ok(refused @ Outcome::AuthError { .. }) => apply(account, waits, refused, clock.at()),
        Ok(outcome) => apply(account, waits, outcome, now),
        // once stored, now an API key or a token from the environment:
        // the CLI is logged in and the account works
        Err(Skip::NoLogin)
            if auth::missing_closes(account, clock.at())
                && cli.and_then(|bin| super::login_read::claude_logged_in(bin, &dir.path, home)) == Some(true) =>
        {
            lx_info!("usage.auth.no_stored_login", "logged in without a stored login; not closed", account = account.name.clone());
            auth::silent(account, now);
            account.read = ReadState::NotCollected
        }
        Err(Skip::NoLogin) => auth::missing(account, clock.at()),
        Err(Skip::Unreadable) => {
            auth::silent(account, now);
            account.read = ReadState::Unreachable
        }
        // Not evidence of a logout, also not after a refusal: an access
        // token runs out every few hours on an account no CLI runs on, and
        // the next CLI started there renews it.  Closed for that, the
        // account would get no pane to renew it and stay closed.  A login
        // that cannot be renewed is refused in the pane using it, which
        // closes the account by itself, or removed by the CLI, which
        // closes it once two looks in a row find none stored.
        Err(Skip::Expired) => {
            auth::silent(account, now);
            account.read = ReadState::TokenExpired(Renew::Pending)
        }
        Err(Skip::Waiting(until)) => {
            auth::silent(account, now);
            account.read = ReadState::RateLimited(until)
        }
    }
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
    let cli = super::login_read::claude_cli(std::env::var_os("PATH").as_deref(), home);
    pass_by(home, waits_file, held, &mut Clock::new(now), cli.as_deref())
}

/// [`pass`] by `clock`, `cli` the one asked about each login.
pub(super) fn pass_by(home: &Path, waits_file: &Path, held: Vec<Account>, clock: &mut Clock, cli: Option<&Path>) -> Vec<Account> {
    let now = clock.began;
    let (dirs, mut out) = read_usage(home, waits_file, held, clock, cli);
    // after every account's usage: a slow CLI holds up no reading, and
    // all of its calls together take at most one call's limit
    let until = std::time::Instant::now() + super::login_read::CLAUDE_WITHIN;
    for (dir, account) in dirs.iter().zip(out.iter_mut()) {
        super::login_read::claude(cli, &dir.path, home, &dir.name, &mut account.login, now, until);
    }
    // the calls above take up the time before it
    look_again(&dirs, home, waits_file, &mut out, clock, cli);
    out
}

/// The second look at each login that came in doubt in this pass: the
/// CLI may have renewed it since.
fn look_again(dirs: &[ConfigDir], home: &Path, waits_file: &Path, accounts: &mut [Account], clock: &mut Clock, cli: Option<&Path>) {
    if !clock.second_look(accounts) {
        return;
    }
    let mut waits = Waits::load(waits_file);
    for (dir, account) in dirs.iter().zip(accounts).filter(|(_, a)| a.auth.look_again_at(clock.began).is_some()) {
        poll(dir, home, account, &mut waits, clock.at(), clock, cli);
        account.expire(clock.at());
    }
    let _ = waits.store(waits_file, clock.at());
}

/// The usage half of a pass: each config directory's account, in the
/// directories' order, asked for its usage.
pub(super) fn read_usage(home: &Path, waits_file: &Path, held: Vec<Account>, clock: &Clock, cli: Option<&Path>) -> (Vec<ConfigDir>, Vec<Account>) {
    let now = clock.began;
    let mut waits = Waits::load(waits_file);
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
        poll(dir, home, &mut account, &mut waits, now, clock, cli);
        account.expire(now);
        out.push(account);
    }
    let _ = waits.store(waits_file, now);
    (dirs, out)
}

#[cfg(test)]
#[path = "claude_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "claude_pass_tests.rs"]
mod pass_tests;
