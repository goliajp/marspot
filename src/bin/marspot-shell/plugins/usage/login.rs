//! When an account's login has to be renewed by a person: the `login`
//! object of each feed row.  Only times and flags are held here; a
//! token is never kept, printed, logged or written.

use marspot_peer::json::{obj, Value};

use super::feed::iso_utc;

/// What is known of one account's login.  `None` is not known.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Login {
    /// Unix seconds by which a person has to log in again: Claude's
    /// login limit, the expiry of Kimi's refresh token.
    pub expires_at: Option<i64>,
    /// Unix seconds the short-lived token runs out, which the CLI
    /// renews itself.
    pub access_expires_at: Option<i64>,
    /// Unix seconds the CLI last renewed the login.
    pub last_refresh: Option<i64>,
    pub logged_in: Option<bool>,
    /// Unix seconds these were read.
    pub read_at: Option<i64>,
    /// Unix seconds a login was last found stored for the account, set
    /// on every pass that finds one: finding none later is then a login
    /// gone, also for one whose token gives no end and was never read.
    pub stored_at: Option<i64>,
}

fn opt_iso(t: Option<i64>) -> Value {
    t.map_or(Value::Null, |t| iso_utc(t).into())
}

fn iso_at(v: &Value, key: &str) -> Option<i64> {
    marspot::cc_usage::parse_iso_utc(v.str_at(key)?.to_string())
}

impl Login {
    pub(super) fn value(&self) -> Value {
        let mut v = obj([
            ("expires_at", opt_iso(self.expires_at)),
            ("access_expires_at", opt_iso(self.access_expires_at)),
            ("last_refresh", opt_iso(self.last_refresh)),
            ("logged_in", self.logged_in.map_or(Value::Null, Value::from)),
            ("read_at", opt_iso(self.read_at)),
        ]);
        // only Claude's reader sets it; the other agents' rows stay as they were
        if let Some(t) = self.stored_at {
            v.set("stored_at", iso_utc(t).into());
        }
        v
    }

    /// The `login` object of a row this module wrote; all unknown for
    /// a row without one.
    pub(super) fn of_row(row: &Value) -> Login {
        let Some(l) = row.get("login").filter(|l| **l != Value::Null) else {
            return Login::default();
        };
        Login {
            expires_at: iso_at(l, "expires_at"),
            access_expires_at: iso_at(l, "access_expires_at"),
            last_refresh: iso_at(l, "last_refresh"),
            logged_in: l.get("logged_in").and_then(Value::bool),
            read_at: iso_at(l, "read_at"),
            stored_at: iso_at(l, "stored_at"),
        }
    }
}

#[cfg(test)]
#[path = "login_tests.rs"]
mod tests;
