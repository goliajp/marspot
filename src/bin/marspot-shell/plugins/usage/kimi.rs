//! Kimi accounts: one per kimi home, read from the endpoint the CLI's
//! own `/usage` panel calls.
//!
//! The login is read and never refreshed or written.  A kimi access
//! token lasts minutes, and the CLI renews it while a session is in
//! use; a renewal from here would race the CLI's own.  So an account is
//! asked only while the token its home holds has not run out, and
//! otherwise keeps its last numbers until the CLI has renewed it --
//! which it does exactly when the account is being spent.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use marspot::kimi_usage::account_name;
use marspot_peer::json::{self, Value};
use marspot_term::lx_info;

use super::claude::{outcome_with, Outcome, Waits};
use super::feed::{Account, Credits, ReadState, Reading, Renew, Window};
use super::http;
use crate::plugins::kimi::{default_home, managed, profile_dirs_in};
use crate::plugins::plain_file;

const MAINLAND_BASE: &str = "https://api.kimi.com/coding/v1";
const GLOBAL_BASE: &str = "https://api.kimi.ai/coding/v1";
/// The name a login's token is kept under when its config names none.
const DEFAULT_SLOT: &str = "kimi-code";
/// The most of a login that is read.
const MAX_LOGIN: u64 = 64 * 1024;
/// A token this close to running out is not sent: it would run out on
/// the way.
const SPARE_SECS: i64 = 15;
/// How often an account's name is asked for again.
const LABEL_EVERY_SECS: i64 = 86_400;
/// The monthly allowance's window in `/usages`.  The name is the one a
/// test body of this module has carried since kimi 2.5.3; no reply from
/// a real account has been seen to confirm it.
const MONTH_WINDOW: &str = "limit_month_total";
/// What the account can still spend once its allowance is used, paid
/// for: the top-level wallet object of `/usages`.  Read from the same
/// test body, unconfirmed against a real account.
const EXTRA_WALLET: &str = "boosterWallet";

#[derive(Debug, PartialEq)]
pub(super) struct Home {
    pub name: String,
    pub path: PathBuf,
}

/// Every kimi home under `home`, each once: the numbered profiles,
/// then the default home unless it is a link to one of them.
pub(super) fn homes(home: &Path) -> Vec<Home> {
    let mut out: Vec<Home> = Vec::new();
    for (n, candidate) in profile_dirs_in(home).into_iter().chain([(0, default_home(home))]) {
        let Ok(real) = std::fs::canonicalize(&candidate) else { continue };
        if real.is_dir() && !out.iter().any(|h| h.path == real) {
            out.push(Home { name: account_name(n), path: real });
        }
    }
    out
}

/// Is this an address on this machine?
pub(super) fn is_local(base: &str) -> bool {
    base.starts_with("http://127.0.0.1:")
}

/// The managed API a home's kimi talks to, in the order kimi settles
/// it: `KIMI_CODE_BASE_URL`, the address its login wrote into
/// `config.toml`, the region the installer marked in `<home>/region`,
/// the mainland service.  None for an address a token is not sent to.
pub(super) fn base_url(env: Option<&str>, configured: Option<&str>, marker: Option<&str>) -> Option<String> {
    let by_region = if marker.map(str::trim) == Some("global") { GLOBAL_BASE } else { MAINLAND_BASE };
    let base = env.or(configured).unwrap_or(by_region).trim_end_matches('/');
    (base.starts_with("https://") || is_local(base)).then(|| base.to_string())
}

/// The file a home's token is in.
pub(super) fn credentials(home: &Path, oauth_key: Option<&str>) -> PathBuf {
    let slot = oauth_key
        .map(|k| k.rsplit('/').next().unwrap_or(k))
        .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'))
        .unwrap_or(DEFAULT_SLOT);
    home.join("credentials").join(format!("{slot}.json"))
}

/// Not `Debug`: it holds the token, and nothing may print one.
pub(super) struct Login {
    pub token: String,
    /// Unix seconds; 0 when the file gives none, which is how kimi
    /// writes a login that has been signed out.
    pub expires_at: i64,
}

pub(super) fn parse_login(text: &str) -> Option<Login> {
    let v = json::parse(text.trim()).ok()?;
    let token = v.str_at("access_token").filter(|t| !t.is_empty())?;
    Some(Login { token: token.to_string(), expires_at: v.get("expires_at").and_then(Value::i64).unwrap_or(0) })
}

/// The login in `file`, whose directory a helper in a container may
/// write to.
fn read_login(file: &Path) -> Option<Login> {
    let (bytes, _) = plain_file::read(file, MAX_LOGIN)?;
    parse_login(std::str::from_utf8(&bytes).ok()?)
}

/// Where an account stands with the collector.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum State {
    Collecting,
    /// The token has run out; the CLI renews it when a session there
    /// is next used.
    TokenExpired,
    /// The service turned down a token that had not run out.
    Refused,
    NoLogin,
}

impl State {
    /// What the feed says of an account in this state, before it is asked.
    fn read_state(self) -> ReadState {
        match self {
            State::Collecting => ReadState::Ok,
            State::TokenExpired => ReadState::TokenExpired(Renew::Pending),
            State::Refused => ReadState::TokenExpired(Renew::Rejected),
            State::NoLogin => ReadState::AuthFailed,
        }
    }

    fn says(self) -> &'static str {
        match self {
            State::Collecting => "collecting",
            State::TokenExpired => "token expired, waiting for the CLI to refresh it",
            State::Refused => "the service refused the token; waiting for the CLI to write a new one",
            State::NoLogin => "no login",
        }
    }
}

/// `refused`: the service turned this very file down.
pub(super) fn state_of(login: Option<&Login>, refused: bool, now: i64) -> State {
    match login {
        None => State::NoLogin,
        Some(l) if l.expires_at <= now + SPARE_SECS => State::TokenExpired,
        Some(_) if refused => State::Refused,
        Some(_) => State::Collecting,
    }
}

/// An RFC 3339 time as unix seconds, its offset applied.
fn unix_of(stamp: &str) -> Option<i64> {
    let utc = marspot::cc_usage::parse_iso_utc(stamp.to_string())?;
    let zone = stamp.get(19..)?.trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let hm = |s: &str| Some(s.get(..2)?.parse::<i64>().ok()? * 3_600 + s.get(3..5)?.parse::<i64>().ok()? * 60);
    match zone.as_bytes().first() {
        Some(b'+') => Some(utc - hm(&zone[1..])?),
        Some(b'-') => Some(utc + hm(&zone[1..])?),
        _ => Some(utc),
    }
}

/// The windows in a `/usages` body: five hours, the week, the month.
/// `used_ratio` is a fraction, written as a number or as a string;
/// `reset_time` is an RFC 3339 time and may be missing.  A body with
/// neither the five hours nor the week says nothing: a row of blanks
/// would read as an account with everything left.  The paid wallet, when
/// there is one, is the row's credits: what is left and what it held.
pub(super) fn parse_usage(body: &str, now: i64) -> Option<Reading> {
    let v = json::parse(body).ok()?;
    let usages = v.get("usages")?;
    let window = |key: &str| {
        let entry = usages.get(key)?;
        let ratio = match entry.get("used_ratio")? {
            Value::Num(n) => *n,
            Value::Str(s) => s.parse().ok()?,
            _ => return None,
        };
        if !ratio.is_finite() {
            return None;
        }
        let reset = entry.str_at("reset_time").and_then(unix_of);
        Some(Window::new(ratio.clamp(0.0, 1.0), reset, now))
    };
    let r = Reading { five_hour: window("limit_5h"), seven_day: window("limit_7d"), month: window(MONTH_WINDOW), credits: wallet(&v), ..Reading::default() };
    (r.five_hour.is_some() || r.seven_day.is_some()).then_some(r)
}

fn wallet(v: &Value) -> Option<Credits> {
    let balance = v.get(EXTRA_WALLET)?.get("balance")?;
    let amount = |key: &str| match balance.get(key)? {
        Value::Num(n) => Some(*n),
        Value::Str(s) => s.parse::<f64>().ok(),
        _ => None,
    }
    .filter(|n| n.is_finite());
    let left = amount("amountLeft")?;
    Some(Credits { enabled: Some(true), balance: Some(left), limit: amount("amount"), ..Credits::default() })
}

/// What a `/me` body calls the account: its address, or else its
/// nickname.
pub(super) fn parse_label(body: &str) -> Option<String> {
    let v = json::parse(body).ok()?;
    v.str_at("user_id").filter(|id| !id.is_empty())?;
    let field = |key: &str| v.str_at(key).filter(|s| !s.is_empty() && s.len() <= 128 && !s.chars().any(char::is_control));
    field("email").or(field("nickname")).map(str::to_string)
}

/// The account's id in a `/me` body.
pub(super) fn parse_user_id(body: &str) -> Option<String> {
    let v = json::parse(body).ok()?;
    let id = v.str_at("user_id").filter(|id| !id.is_empty() && id.len() <= 128 && !id.chars().any(char::is_control))?;
    Some(id.to_string())
}

/// What the collector remembers about kimi between passes.
#[derive(Default)]
pub(super) struct Kimi {
    states: HashMap<String, State>,
    /// Per account, the token file the service turned down, by when it
    /// was written: it is not sent again.
    refused: HashMap<String, SystemTime>,
    /// Per account, when its name was last read.
    labelled: HashMap<String, i64>,
}

impl Kimi {
    /// One pass over every kimi home under `home`.  With `local_only`,
    /// only an account whose API is on this machine is asked.
    pub(super) fn pass(&mut self, home: &Path, waits_file: &Path, held: Vec<Account>, now: i64, local_only: bool) -> Vec<Account> {
        let env_base = std::env::var("KIMI_CODE_BASE_URL").ok();
        let mut waits = Waits::parse(&std::fs::read_to_string(waits_file).unwrap_or_default());
        let before = waits.to_json();
        waits.prune(now);
        let mut held = held;
        let mut out = Vec::new();
        for h in homes(home) {
            let mut account = match held.iter().position(|a| a.name == h.name) {
                Some(i) => held.swap_remove(i),
                None => Account { name: h.name.clone(), ..Account::default() },
            };
            let config = managed(&h.path);
            let marker = std::fs::read_to_string(h.path.join("region")).ok();
            let base = base_url(env_base.as_deref(), config.base_url.as_deref(), marker.as_deref());
            account.read = ReadState::NotCollected;
            if let Some(base) = base.filter(|b| !local_only || is_local(b)) {
                let file = credentials(&h.path, config.oauth_key.as_deref());
                let state = self.poll(&base, &file, &mut account, &mut waits, now);
                if self.states.insert(h.name.clone(), state) != Some(state) {
                    lx_info!("usage.kimi.state", state.says(), account = h.name.clone());
                }
            }
            account.expire(now);
            out.push(account);
        }
        let known = |name: &String| out.iter().any(|a| a.name == *name);
        self.states.retain(|name, _| known(name));
        self.refused.retain(|name, _| known(name));
        self.labelled.retain(|name, _| known(name));
        if waits.to_json() != before {
            let _ = super::feed::write_atomic(waits_file, &waits.to_json());
        }
        out
    }

    /// Ask the service about one account, when its token allows.
    fn poll(&mut self, base: &str, file: &Path, account: &mut Account, waits: &mut Waits, now: i64) -> State {
        let login = read_login(file);
        let written = std::fs::symlink_metadata(file).and_then(|m| m.modified()).ok();
        let refused = written.is_some() && self.refused.get(&account.name) == written.as_ref();
        let state = state_of(login.as_ref(), refused, now);
        account.read = match waits.until(&account.name, now) {
            Some(until) if state == State::Collecting => ReadState::RateLimited(until),
            _ => state.read_state(),
        };
        let Some(login) = login.filter(|_| account.read == ReadState::Ok) else {
            return state;
        };
        match outcome_with(http::get_bare(&format!("{base}/usages"), &login.token).as_ref(), now, parse_usage) {
            Outcome::Read(reading) => {
                account.absorb(reading, now);
                self.label(base, &login, account, now);
            }
            Outcome::Wait(until) => {
                account.read = ReadState::RateLimited(until);
                waits.wait(&account.name, until);
            }
            // the row keeps its numbers: a login that is really gone is
            // for the session there to find out, not for a feed to
            // empty the account on
            Outcome::AuthError => {
                if let Some(at) = written {
                    self.refused.insert(account.name.clone(), at);
                }
                account.read = State::Refused.read_state();
                return State::Refused;
            }
            Outcome::Nothing => account.read = ReadState::Unreachable,
        }
        State::Collecting
    }

    /// Read the account's name once a day; it does not change with the
    /// token.
    fn label(&mut self, base: &str, login: &Login, account: &mut Account, now: i64) {
        if self.labelled.get(&account.name).is_some_and(|at| now - at < LABEL_EVERY_SECS) {
            return;
        }
        self.labelled.insert(account.name.clone(), now);
        let answer = http::get_bare(&format!("{base}/me"), &login.token).filter(|r| r.status == 200);
        let Some(answer) = answer else { return };
        if let Some(label) = parse_label(&answer.body) {
            account.email = label;
            account.account_id = parse_user_id(&answer.body);
        }
    }
}

#[cfg(test)]
#[path = "kimi_tests.rs"]
mod tests;
