//! The usage endpoint the CLI's own `/usage` screen calls: one GET per
//! account, and what its answer says.  Nothing here sends a message:
//! that is a paid call, and this runs unattended.

use std::path::Path;
use std::time::{Duration, Instant};

use marspot_json::{self as json, Value};

use crate::dirs::ConfigDir;
use crate::http::{self, Response};
use crate::login::Stored;
use crate::reading::{Credits, ModelWindow, Reading, WEEK_MINUTES, Window};
use crate::waits::Waits;

pub const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
/// How long to stay away after a 429 that does not say.
const DEFAULT_RETRY_SECS: i64 = 300;

fn f64_at(v: &Value, key: &str) -> Option<f64> {
    match v.get(key) {
        Some(Value::Num(n)) => Some(*n),
        _ => None,
    }
}

/// The windows and credits in a usage body.  Only `limits[]` is read:
/// the body's other fields are older spellings of the same windows.
pub fn parse_usage(body: &str, now: i64) -> Option<Reading> {
    let v = json::parse(body).ok()?;
    let Some(Value::Arr(limits)) = v.get("limits") else {
        return None;
    };
    let mut r = Reading { credits: credits_of(&v), ..Reading::default() };
    for l in limits {
        let Some(percent) = f64_at(l, "percent") else { continue };
        let window = Window {
            util: percent / 100.0,
            reset: l.str_at("resets_at").and_then(marspot_adapters::claude::text::unix_of_iso),
            severity: l.str_at("severity").map(str::to_string),
            is_active: l.get("is_active").and_then(Value::bool),
            seen: now,
        };
        match l.str_at("kind") {
            Some("session") => r.five_hour = Some(window),
            Some("weekly_all") => r.seven_day = Some(window),
            Some("weekly_scoped") => {
                if let Some(label) = l.at(&["scope", "model", "display_name"]).and_then(Value::str) {
                    r.models.push(ModelWindow { label: label.to_string(), minutes: Some(WEEK_MINUTES), window });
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
pub enum Outcome {
    Read(Reading),
    /// Refused for now; do not ask again before this unix time.
    Wait(i64),
    /// The login was refused, with this status.  `current`: it is still
    /// the one stored, as [`ask`] reads it after the refusal; never so
    /// of one from the file while the keychain could not be read.
    AuthError { http: u16, current: bool },
    /// No answer, or one that says nothing about the account.
    Nothing,
}

pub fn outcome(resp: Option<&Response>, now: i64) -> Outcome {
    outcome_with(resp, now, parse_usage)
}

/// The same reading of a status for any provider's usage endpoint;
/// `parse` reads that provider's body.
pub fn outcome_with(resp: Option<&Response>, now: i64, parse: impl Fn(&str, i64) -> Option<Reading>) -> Outcome {
    match resp {
        Some(r) if r.status == 200 => parse(&r.body, now).map_or(Outcome::Nothing, Outcome::Read),
        Some(r) if r.status == 429 => Outcome::Wait(now + r.retry_after.unwrap_or(DEFAULT_RETRY_SECS)),
        Some(r) if r.status == 401 || r.status == 403 => Outcome::AuthError { http: r.status, current: true },
        _ => Outcome::Nothing,
    }
}

/// What the login said, the token left out.
#[derive(Debug, PartialEq)]
pub struct LoginFacts {
    pub tier: Option<String>,
    /// When the token ends, unix seconds.
    pub expires_at: Option<i64>,
}

/// Why the endpoint was not asked.
#[derive(Debug, PartialEq)]
pub enum Skip {
    /// None is stored.
    NoLogin,
    /// What is stored could not be read.
    Unreadable,
    Expired,
    /// It said to stay away until this unix time.
    Waiting(i64),
}

#[derive(Debug, PartialEq)]
pub struct Asked {
    /// None when no login was read.
    pub login: Option<LoginFacts>,
    pub got: Result<Outcome, Skip>,
}

/// Ask the endpoint about the account at `dir`, unless no login could
/// be read, it has run out or the endpoint said to stay away.  The
/// keychain is given `within` to answer, curl its own limit.  After a
/// refusal the login is read once more, in what is left of `within`: the
/// CLI may have replaced it while the request was out.
pub fn ask(dir: &ConfigDir, home: &Path, waits: &Waits, now: i64, within: Duration) -> Asked {
    let started = Instant::now();
    let read = crate::login::read_login_within(&dir.path, home, within);
    let left = within.saturating_sub(started.elapsed());
    let (login, sure) = match read {
        Stored::Login(login) => (login, true),
        Stored::Leftover(login) => (login, false),
        Stored::Absent => return Asked { login: None, got: Err(Skip::NoLogin) },
        Stored::Unreadable => return Asked { login: None, got: Err(Skip::Unreadable) },
    };
    let facts = LoginFacts { tier: login.tier.clone(), expires_at: login.expires_at.map(|ms| ms / 1000) };
    let got = if login.expired(now) {
        Err(Skip::Expired)
    } else if let Some(until) = waits.until(&dir.email, now) {
        Err(Skip::Waiting(until))
    } else {
        let mut got = outcome(http::get(USAGE_URL, &login.token).as_ref(), now);
        if let Outcome::AuthError { current, .. } = &mut got {
            let again = || crate::login::read_login_within(&dir.path, home, left);
            *current = sure && matches!(again(), Stored::Login(s) if s.token == login.token);
        }
        Ok(got)
    };
    Asked { login: Some(facts), got }
}

#[cfg(test)]
#[path = "endpoint_tests.rs"]
mod tests;
