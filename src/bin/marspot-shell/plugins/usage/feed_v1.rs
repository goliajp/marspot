//! The parts of a feed row that say who the account is and how its
//! collection stands, apart from the numbers: identity, the state of
//! the last read, when the next one may happen, stored resets.
//!
//! Every feed file carries `version`; a reader skips the fields it does
//! not know.  Version 1 is the first with a version field: a file
//! without one is version 0, which named accounts by address.

use marspot_peer::json::{obj, Value};

use super::feed::{iso_utc, Account, Auth, Window};

pub(super) const VERSION: i64 = 1;

/// How the last attempt to read an account went.  Kept apart from the
/// numbers, which stay as the last good read left them.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) enum ReadState {
    Ok,
    /// The provider said not to ask before this unix time.
    RateLimited(i64),
    /// The login's token has run out, or was turned down before it did;
    /// the CLI renews it, marspot never does.
    TokenExpired(Renew),
    /// No login, or one the provider refuses: a person has to log in.
    AuthFailed,
    /// The attempt got no answer that says anything about the account,
    /// one refusal of its login among them ([`Auth`]).
    Unreachable,
    /// Nothing was asked.
    #[default]
    NotCollected,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Renew {
    /// Waiting for the CLI to renew it, which it does when next used.
    Pending,
    /// The service turned down a token that had not run out; waiting for
    /// the CLI to write a new one.
    Rejected,
}

impl ReadState {
    fn word(&self) -> &'static str {
        match self {
            ReadState::Ok => "ok",
            ReadState::RateLimited(_) => "rate_limited",
            ReadState::TokenExpired(_) => "token_expired",
            ReadState::AuthFailed => "auth_failed",
            ReadState::Unreachable => "unreachable",
            ReadState::NotCollected => "not_collected",
        }
    }

    fn value(&self) -> Value {
        let until = match self {
            ReadState::RateLimited(t) => iso_utc(*t).into(),
            _ => Value::Null,
        };
        let renew = match self {
            ReadState::TokenExpired(Renew::Pending) => "pending".into(),
            ReadState::TokenExpired(Renew::Rejected) => "rejected".into(),
            _ => Value::Null,
        };
        obj([("status", self.word().into()), ("until", until), ("cli_renew", renew)])
    }

    fn of_value(v: &Value) -> Option<ReadState> {
        Some(match v.str_at("status")? {
            "ok" => ReadState::Ok,
            "rate_limited" => ReadState::RateLimited(iso_at(v, "until")?),
            "token_expired" if v.str_at("cli_renew") == Some("rejected") => ReadState::TokenExpired(Renew::Rejected),
            "token_expired" => ReadState::TokenExpired(Renew::Pending),
            "auth_failed" => ReadState::AuthFailed,
            "unreachable" => ReadState::Unreachable,
            _ => ReadState::NotCollected,
        })
    }
}

/// Claimable stored resets of an account, as the provider listed them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct StoredResets {
    pub available: u32,
    /// Unix seconds the soonest of them runs out; `None` when none says.
    pub nearest_expiry: Option<i64>,
}

fn iso_at(v: &Value, key: &str) -> Option<i64> {
    marspot::cc_usage::parse_iso_utc(v.str_at(key)?.to_string())
}

fn opt_iso(t: Option<i64>) -> Value {
    t.map_or(Value::Null, |t| iso_utc(t).into())
}

/// The account's number: 0 for the unnumbered home.
pub(super) fn profile(a: &Account) -> Value {
    super::samples::profile_of(&a.name).map_or(Value::Null, |n| i64::from(n).into())
}

/// Identity, collection state and stored resets, into `row`.
pub(super) fn into_row(a: &Account, row: &mut Value) {
    row.set("collection", a.read.value());
    row.set("collected_at", opt_iso((a.last_read > 0).then_some(a.last_read)));
    // a read that did not carry a window leaves the held one, older
    // than collected_at: each says when it was read itself
    let seen = |w: &Option<Window>| opt_iso(w.as_ref().map(|w| w.seen));
    row.set("as_of_5h", seen(&a.five_hour));
    row.set("as_of_7d", seen(&a.seven_day));
    if a.month.is_some() {
        row.set("as_of_month", seen(&a.month));
    }
    row.set("next_read_at", opt_iso(a.next_read_at));
    let stored = a.stored.map_or(Value::Null, |s| {
        obj([("available", i64::from(s.available).into()), ("nearest_expiry", s.nearest_expiry.map_or(Value::Null, Value::from))])
    });
    row.set("stored_resets", stored);
    row.set("login", a.login.value());
}

/// What [`into_row`] wrote, back into `a`.  A version 0 row has none of
/// it: its state follows from its old status, or nothing was asked.
pub(super) fn from_row(row: &Value, a: &mut Account) {
    a.account_id = row.str_at("account_id").map(str::to_string);
    a.login = super::login::Login::of_row(row);
    a.read = match row.get("collection").and_then(ReadState::of_value) {
        Some(state) => state,
        None if a.auth == Auth::LoggedOut => ReadState::AuthFailed,
        None => ReadState::NotCollected,
    };
    a.next_read_at = iso_at(row, "next_read_at");
    a.stored = row.get("stored_resets").filter(|s| **s != Value::Null).and_then(|s| {
        let available = u32::try_from(s.get("available")?.i64()?).ok()?;
        Some(StoredResets { available, nearest_expiry: s.get("nearest_expiry").and_then(Value::i64) })
    });
}

/// The earliest time each account's usage may be asked for again: the
/// next pass, or later when the provider said to wait.  An account that
/// is not asked has none.
pub(super) fn stamp_next_reads(accounts: &mut [Account], now: i64, every_secs: i64) {
    for a in accounts {
        a.next_read_at = match a.read {
            ReadState::NotCollected => None,
            ReadState::RateLimited(until) => Some(until.max(now + every_secs)),
            _ => Some(now + every_secs),
        };
    }
}

#[cfg(test)]
#[path = "feed_v1_tests.rs"]
mod tests;
