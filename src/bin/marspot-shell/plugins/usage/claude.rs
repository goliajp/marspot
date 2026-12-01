//! Claude accounts: one per config directory, read from the usage
//! endpoint the CLI's own `/usage` screen calls.
//!
//! The login is read and never refreshed.  A refresh from outside the
//! CLI invalidates the token the CLI holds, which logs the account out.
//! Nothing here sends a message either: that is a paid call, and this
//! runs unattended every few minutes.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use marspot_peer::json::{self, Value};

use super::feed::{Account, Credits, ModelWindow, ReadState, Reading, Renew, Window, WEEK_MINUTES};
use super::http::{self, Response};
use super::sha256;
use crate::bounded;

pub(super) use super::waits::Waits;

const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
/// How long to stay away after a 429 that does not say.
const DEFAULT_RETRY_SECS: i64 = 300;

/// One config directory and the account logged in there.
#[derive(Debug, PartialEq)]
pub(super) struct ConfigDir {
    pub name: String,
    pub path: PathBuf,
    pub email: String,
    /// `oauthAccount.accountUuid` of its config.
    pub account_id: Option<String>,
}

/// Every logged-in config directory under `home`, one per account.  A
/// numbered profile comes before `~/.claude`, so an account logged in
/// at both is named after the profile.
pub(super) fn config_dirs(home: &Path) -> Vec<ConfigDir> {
    use crate::plugins::claudecode::discover_profiles_in;
    let mut out: Vec<ConfigDir> = Vec::new();
    let mut add = |name: String, path: PathBuf, (email, account_id): (String, Option<String>)| {
        if !out.iter().any(|d| d.email == email) {
            out.push(ConfigDir { name, path, email, account_id });
        }
    };
    for n in discover_profiles_in(home) {
        let path = home.join(format!(".claude-profile-{n}"));
        if let Some(who) = identity(&path.join(".claude.json")) {
            add(format!("Claude {n}"), path, who);
        }
    }
    let default = home.join(".claude");
    // without CLAUDE_CONFIG_DIR the CLI keeps this file beside the
    // directory, not in it
    let who = identity(&default.join(".claude.json")).or_else(|| identity(&home.join(".claude.json")));
    if let Some(who) = who.filter(|_| default.is_dir()) {
        add("Claude".into(), default, who);
    }
    out
}

/// The address and the account's id in a CLI config, read once.
fn identity(config: &Path) -> Option<(String, Option<String>)> {
    let body = std::fs::read_to_string(config).ok()?;
    let email = crate::plugins::claudecode::email_in_text(&body)?;
    Some((email, account_id_in(&body)))
}

/// `oauthAccount.accountUuid` in a CLI config's text, looked for only
/// inside that object, which holds no nested one.
pub(super) fn account_id_in(body: &str) -> Option<String> {
    let at = body.find("\"oauthAccount\"")?;
    let object = &body[at..at + body[at..].find('}')?];
    let key = object.find("\"accountUuid\"")? + "\"accountUuid\"".len();
    let value = object[key..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    let id = &value[..value.find('"')?];
    (!id.is_empty()).then(|| id.to_string())
}

/// The keychain entry Claude Code keeps a config directory's login in.
pub(super) fn keychain_service(dir: &Path, home: &Path) -> String {
    const BASE: &str = "Claude Code-credentials";
    if dir == home.join(".claude") {
        return BASE.into();
    }
    let digest = sha256::digest(dir.to_string_lossy().as_bytes());
    format!("{BASE}-{}", sha256::hex(&digest[..4]))
}

/// Not `Debug`: it holds the token, and nothing may print one.
pub(in crate::plugins) struct Login {
    pub token: String,
    /// Unix milliseconds.
    pub expires_at: Option<i64>,
    pub tier: Option<String>,
}

impl Login {
    fn expired(&self, now: i64) -> bool {
        self.expires_at.is_some_and(|ms| ms / 1000 <= now)
    }
}

pub(super) fn parse_login(text: &str) -> Option<Login> {
    let v = json::parse(text.trim()).ok()?;
    let oauth = v.get("claudeAiOauth")?;
    Some(Login {
        token: oauth.str_at("accessToken")?.to_string(),
        expires_at: oauth.get("expiresAt").and_then(Value::i64),
        tier: oauth.str_at("rateLimitTier").map(str::to_string),
    })
}

/// The login of one config directory: the keychain, then the file the
/// CLI writes where it has no keychain.
fn read_login(dir: &Path, home: &Path) -> Option<Login> {
    let out = keychain(dir, home).stdin(Stdio::null()).stderr(Stdio::null()).output().ok();
    let found = out.filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned());
    login_of(found, dir)
}

/// [`read_login`], the keychain being given `within` to answer: a locked
/// one asks on the screen.
pub(super) fn read_login_within(dir: &Path, home: &Path, within: Duration) -> Option<Login> {
    let out = bounded::run(&mut keychain(dir, home), None, within).ok();
    login_of(out.filter(|o| o.ok).map(|o| o.stdout), dir)
}

#[cfg(test)]
thread_local! {
    static KEYCHAIN: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Run `f` with `security` standing in for `/usr/bin/security` on this
/// thread.
#[cfg(test)]
pub(super) fn with_keychain<T>(security: PathBuf, f: impl FnOnce() -> T) -> T {
    KEYCHAIN.with(|c| *c.borrow_mut() = Some(security));
    let out = f();
    KEYCHAIN.with(|c| *c.borrow_mut() = None);
    out
}

fn security() -> PathBuf {
    #[cfg(test)]
    if let Some(p) = KEYCHAIN.with(|c| c.borrow().clone()) {
        return p;
    }
    PathBuf::from("/usr/bin/security")
}

fn keychain(dir: &Path, home: &Path) -> Command {
    let mut cmd = Command::new(security());
    cmd.args(["find-generic-password", "-s", &keychain_service(dir, home), "-w"]);
    cmd
}

fn login_of(found: Option<String>, dir: &Path) -> Option<Login> {
    found
        .and_then(|t| parse_login(&t))
        .or_else(|| parse_login(&std::fs::read_to_string(dir.join(".credentials.json")).ok()?))
}

fn f64_at(v: &Value, key: &str) -> Option<f64> {
    match v.get(key) {
        Some(Value::Num(n)) => Some(*n),
        _ => None,
    }
}

/// The windows and credits in a usage body.  Only `limits[]` is read:
/// the body's other fields are older spellings of the same windows.
pub(super) fn parse_usage(body: &str, now: i64) -> Option<Reading> {
    let v = json::parse(body).ok()?;
    let Some(Value::Arr(limits)) = v.get("limits") else {
        return None;
    };
    let mut r = Reading { credits: credits_of(&v), ..Reading::default() };
    for l in limits {
        let Some(percent) = f64_at(l, "percent") else { continue };
        let window = Window {
            util: percent / 100.0,
            reset: l.str_at("resets_at").and_then(|s| marspot::cc_usage::parse_iso_utc(s.to_string())),
            severity: l.str_at("severity").map(str::to_string),
            is_active: l.get("is_active").and_then(Value::bool),
            seen: now,
        };
        match l.str_at("kind") {
            Some("session") => r.five_hour = Some(window),
            Some("weekly_all") => r.seven_day = Some(window),
            Some("weekly_scoped") => {
                if let Some(label) = l.at(&["scope", "model", "display_name"]).and_then(Value::str) {
                    r.models.push(ModelWindow { label: label.to_string(), minutes: WEEK_MINUTES, window });
                }
            }
            _ => {}
        }
    }
    Some(r)
}

fn credits_of(v: &Value) -> Option<Credits> {
    let present = |key: &str| v.get(key).filter(|x| **x != Value::Null);
    let (extra, spend) = (present("extra_usage"), present("spend"));
    if extra.is_none() && spend.is_none() {
        return None;
    }
    let flag = |o: Option<&Value>, key: &str| o?.get(key)?.bool();
    let reason = |o: Option<&Value>| Some(o?.str_at("disabled_reason")?.to_string());
    let money = |key: &str| {
        let m = spend?.get(key)?;
        let exponent = m.get("exponent").and_then(Value::i64).unwrap_or(2);
        Some(f64_at(m, "amount_minor")? / 10f64.powi(exponent as i32))
    };
    let (used, limit) = (money("used"), money("limit"));
    Some(Credits {
        enabled: flag(extra, "is_enabled").or(flag(spend, "enabled")),
        balance: used.zip(limit).map(|(u, l)| l - u),
        used,
        limit,
        utilization: spend.and_then(|s| f64_at(s, "percent")).map(|p| p / 100.0),
        disabled_reason: reason(spend)
            .or_else(|| reason(extra))
            .or_else(|| (flag(extra, "user_disabled") == Some(true)).then(|| "user_disabled".into()))
            .or_else(|| (flag(extra, "credits_ever_enabled") == Some(false)).then(|| "never_enabled".into())),
        ..Credits::default()
    })
}

/// What one request to the usage endpoint came to.
#[derive(Debug, PartialEq)]
// one of these per account per pass, held for a moment: boxing the
// reading would add an allocation to save nothing
#[allow(clippy::large_enum_variant)]
pub(super) enum Outcome {
    Read(Reading),
    /// Refused for now; do not ask again before this unix time.
    Wait(i64),
    AuthError,
    /// No answer, or one that says nothing about the account.
    Nothing,
}

pub(super) fn outcome(resp: Option<&Response>, now: i64) -> Outcome {
    outcome_with(resp, now, parse_usage)
}

/// The same reading of a status for any provider's usage endpoint;
/// `parse` reads that provider's body.
pub(super) fn outcome_with(resp: Option<&Response>, now: i64, parse: impl Fn(&str, i64) -> Option<Reading>) -> Outcome {
    match resp {
        Some(r) if r.status == 200 => parse(&r.body, now).map_or(Outcome::Nothing, Outcome::Read),
        Some(r) if r.status == 429 => Outcome::Wait(now + r.retry_after.unwrap_or(DEFAULT_RETRY_SECS)),
        Some(r) if r.status == 401 || r.status == 403 => Outcome::AuthError,
        _ => Outcome::Nothing,
    }
}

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
    let login = read_login(&dir.path, home).ok_or(ReadState::AuthFailed)?;
    if let Some(tier) = &login.tier {
        account.tier = tier.clone();
    }
    account.login.access_expires_at = login.expires_at.map(|ms| ms / 1000);
    if login.expired(now) {
        return Err(ReadState::TokenExpired(Renew::Pending));
    }
    if let Some(until) = waits.until(&dir.email, now) {
        return Err(ReadState::RateLimited(until));
    }
    Ok(outcome(http::get(USAGE_URL, &login.token).as_ref(), now))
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
    let mut waits = Waits::parse(&std::fs::read_to_string(waits_file).unwrap_or_default());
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
        let _ = super::feed::write_atomic(waits_file, &waits.to_json());
    }
    (dirs, out)
}

#[cfg(test)]
#[path = "claude_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "claude_pass_tests.rs"]
mod pass_tests;
