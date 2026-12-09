//! The switch rules' P4b for codex and gemini: the account a pane is on
//! has a login that has lapsed or is about to, as the `login` object of
//! its usage feed row says (`judge`).  A login read longer ago than
//! [`FRESH_S`] says nothing: the person may have logged in again since.
//!
//! This column never moves a pane by itself; it only tells the table
//! where the pane stands.  A pane a person uses to renew the login is
//! in a login flow or was started or placed by hand, columns the table
//! reads first, and those hold it.

use std::path::Path;

use marspot::cc_usage::login::{judge, LoginAgent, LoginFacts};
use marspot_peer::json::{self, Value};

/// How old a login reading may be and still count.
pub(crate) const FRESH_S: i64 = 15 * 60;

fn iso(v: &Value, key: &str) -> Option<i64> {
    marspot::cc_usage::parse_iso_utc(v.str_at(key)?.to_string())
}

/// Since when account `name`'s login has needed a person, as the feed
/// `body` read it within [`FRESH_S`] of `now`; None when it does not or
/// nothing recent is known.
pub(crate) fn lapsed_in(body: &str, agent: LoginAgent, name: &str, now: i64) -> Option<i64> {
    let feed = json::parse(body).ok()?;
    let rows = feed.get("accounts").map_or(&[][..], Value::arr);
    let row = rows.iter().find(|r| r.str_at("name") == Some(name))?;
    let login = row.get("login").filter(|l| **l != Value::Null)?;
    let read_at = iso(login, "read_at").filter(|at| now - at < FRESH_S)?;
    let facts = LoginFacts {
        expires_at: iso(login, "expires_at"),
        last_refresh: iso(login, "last_refresh"),
        logged_in: login.get("logged_in").and_then(Value::bool),
        refused: row.at(&["collection", "status"]).and_then(Value::str) == Some("auth_failed"),
    };
    judge(agent, &facts, now).map(|_| read_at)
}

/// [`lapsed_in`] of the feed file at `path`.
pub(crate) fn lapsed(path: &Path, agent: LoginAgent, name: &str, now: i64) -> Option<i64> {
    lapsed_in(&std::fs::read_to_string(path).ok()?, agent, name, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugins::usage::iso_utc;

    const NOW: i64 = 1_800_000_000;

    fn feed(name: &str, login: &str, collection: &str) -> String {
        format!(r#"{{"generated_at":"{}","accounts":[{{"name":"{name}","status":"unknown","collection":{collection},"login":{login}}}]}}"#, iso_utc(NOW))
    }

    fn login(read_ago: i64, logged_in: bool, refresh_days_ago: i64) -> String {
        format!(r#"{{"expires_at":null,"last_refresh":"{}","logged_in":{logged_in},"read_at":"{}"}}"#, iso_utc(NOW - refresh_days_ago * 86_400), iso_utc(NOW - read_ago))
    }

    /// Each reading of a codex and a gemini login, and what it makes of
    /// the column: lapsed or about to (since it was read), or nothing.
    #[test]
    fn a_recent_login_reading_that_needs_a_person_is_p4b() {
        let ok = r#"{"status":"ok"}"#;
        let cases: [(LoginAgent, &str, String, &str, Option<i64>, &str); 8] = [
            (LoginAgent::Codex, "Codex 2", login(60, true, 1), ok, None, "renewed yesterday"),
            (LoginAgent::Codex, "Codex 2", login(60, true, 22), ok, Some(NOW - 60), "three weeks unrenewed"),
            (LoginAgent::Codex, "Codex 2", login(60, false, 1), ok, Some(NOW - 60), "signed out"),
            (LoginAgent::Codex, "Codex 2", login(60, true, 1), r#"{"status":"auth_failed"}"#, Some(NOW - 60), "renewal refused"),
            (LoginAgent::Codex, "Codex 2", login(FRESH_S, false, 1), ok, None, "read too long ago"),
            (LoginAgent::Codex, "Codex 3", login(60, false, 1), ok, None, "another account's row"),
            (LoginAgent::Gemini, "Gemini", login(60, true, 160), ok, Some(NOW - 60), "five months unused"),
            (LoginAgent::Gemini, "Gemini", login(60, true, 30), ok, None, "used last month"),
        ];
        for (agent, asked, l, collection, want, why) in cases {
            let name = if agent == LoginAgent::Codex { "Codex 2" } else { "Gemini" };
            assert_eq!(lapsed_in(&feed(name, &l, collection), agent, asked, NOW), want, "{why}");
        }
        assert_eq!(lapsed_in(&feed("Codex 2", "null", ok), LoginAgent::Codex, "Codex 2", NOW), None, "no login object");
        assert_eq!(lapsed(Path::new("/nonexistent/feed.json"), LoginAgent::Gemini, "Gemini", NOW), None);
    }

    /// A gemini row the shell writes once the account refused is
    /// `rejected` with nothing collected: a quota, not a login, so the
    /// column stays as the login says.
    #[test]
    fn a_gemini_refusal_in_the_feed_is_no_lapse() {
        let ok = r#"{"status":"not_collected","until":null,"cli_renew":null}"#;
        let used = feed("Gemini 1", &login(60, true, 30), ok).replace(r#""status":"unknown""#, r#""status":"rejected""#);
        assert!(used.contains(r#""status":"rejected""#));
        assert_eq!(lapsed_in(&used, LoginAgent::Gemini, "Gemini 1", NOW), None);
        let unused = feed("Gemini 1", &login(60, true, 160), ok).replace(r#""status":"unknown""#, r#""status":"rejected""#);
        assert_eq!(lapsed_in(&unused, LoginAgent::Gemini, "Gemini 1", NOW), Some(NOW - 60), "an unused login still is");
    }
}
