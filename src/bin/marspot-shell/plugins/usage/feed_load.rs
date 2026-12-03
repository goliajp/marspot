//! Reading back a feed file this module wrote.

use marspot_peer::json::{self, Value};

use super::feed::{Account, Auth, Credits, ModelWindow, Window, WEEK_MINUTES};

/// The accounts in a feed file this module wrote, so a restart carries
/// on from the last observations instead of from nothing.
pub(super) fn load(body: &str) -> Vec<Account> {
    let Ok(v) = json::parse(body) else {
        return Vec::new();
    };
    v.get("accounts").map(Value::arr).unwrap_or_default().iter().map(account_of).collect()
}

fn f64_at(v: &Value, key: &str) -> Option<f64> {
    match v.get(key) {
        Some(Value::Num(n)) => Some(*n),
        _ => None,
    }
}

fn iso_at(v: &Value, key: &str) -> Option<i64> {
    marspot::cc_usage::parse_iso_utc(v.str_at(key)?.to_string())
}

fn account_of(row: &Value) -> Account {
    let collected = iso_at(row, "collected_at").unwrap_or(0);
    let limits_seen = iso_at(row, "limits_as_of").unwrap_or(collected);
    // a row before per-window times was read all at once
    let own = |util: &str, reset: &str, as_of: &str| {
        let reset = row.get(reset).and_then(Value::i64);
        f64_at(row, util).map(|u| Window::new(u, reset, iso_at(row, as_of).unwrap_or(collected)))
    };
    let models = row.get("model_limits").map(Value::arr).unwrap_or_default();
    let credits = row.get("credits").filter(|c| **c != Value::Null).map(credits_of);
    let mut a = Account {
        name: row.str_at("name").unwrap_or_default().to_string(),
        // only a version 0 row has one; later ones are matched to theirs
        // from the address file
        email: row.str_at("email").unwrap_or_default().to_string(),
        tier: row.str_at("tier").unwrap_or_default().to_string(),
        // a doubt is not written: the first pass after a restart looks for itself
        auth: if row.str_at("status") == Some("auth_error") { Auth::LoggedOut } else { Auth::Ok },
        limit_reached: false,
        five_hour: own("utilization_5h", "reset_5h", "as_of_5h"),
        seven_day: own("utilization_7d", "reset_7d", "as_of_7d"),
        month: own("utilization_month", "reset_month", "as_of_month"),
        models: models.iter().filter_map(|m| model_of(m, limits_seen)).collect(),
        credits_seen: if credits.is_some() { collected } else { 0 },
        credits,
        last_read: collected,
        ..Account::default()
    };
    super::feed_v1::from_row(row, &mut a);
    // a refusal the windows do not account for was the provider's word
    a.limit_reached = row.str_at("status") == Some("rejected") && a.status() != "rejected";
    a
}

fn model_of(m: &Value, seen: i64) -> Option<ModelWindow> {
    Some(ModelWindow {
        label: m.str_at("label")?.to_string(),
        minutes: m.get("window_minutes").and_then(Value::i64).unwrap_or(WEEK_MINUTES),
        window: Window {
            util: f64_at(m, "utilization")?,
            reset: m.get("reset").and_then(Value::i64),
            severity: m.str_at("severity").map(str::to_string),
            is_active: m.get("is_active").and_then(Value::bool),
            seen: iso_at(m, "as_of").unwrap_or(seen),
        },
    })
}

fn credits_of(c: &Value) -> Credits {
    let mut out = Credits {
        enabled: c.get("enabled").and_then(Value::bool),
        unlimited: c.get("unlimited").and_then(Value::bool),
        balance: f64_at(c, "balance"),
        used: f64_at(c, "used"),
        limit: f64_at(c, "limit"),
        utilization: f64_at(c, "utilization"),
        disabled_reason: c.str_at("disabled_reason").map(str::to_string),
        ..Credits::default()
    };
    super::credits::read_wallet_fields(c, &mut out);
    out
}
