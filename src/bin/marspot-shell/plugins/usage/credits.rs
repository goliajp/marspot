//! The Codex accounts' paid balances, each pass: what marspot read
//! itself (the app-server's answer or the rollouts' newest reading,
//! whichever is newer) goes to the samples and fills the spend fields
//! of marspot's own feed.

use marspot_peer::json::{obj, Value};
use marspot_term::{lx_info, lx_warn};

use super::feed::Account;
use super::samples::{profile_of, Balance, Samples};
use super::feed::Credits;
use marspot_agent::types::wallet::{Cap, Lot, View};

/// marspot's own reading of each Codex account's balance: the newer of
/// the app-server's and the rollouts'.  An account whose balance read
/// neither way has none.
pub(super) fn own_balances(accounts: &[Account], views: &[(u8, View)]) -> Vec<Balance> {
    let mut out: Vec<Balance> = accounts
        .iter()
        .filter_map(|a| {
            let c = a.credits.as_ref()?;
            let at = c.observed_at.unwrap_or(a.credits_seen);
            Some(Balance { name: a.name.clone(), profile: profile_of(&a.name)?, at, balance: c.balance?, unit: "credits" })
        })
        .collect();
    for (profile, v) in views {
        match out.iter_mut().find(|b| b.profile == *profile) {
            Some(b) if b.at >= v.at => {}
            Some(b) => (b.at, b.balance) = (v.at, v.balance),
            None => out.push(Balance { name: format!("Codex {profile}"), profile: *profile, at: v.at, balance: v.balance, unit: "credits" }),
        }
    }
    marspot_sort::by_key(&mut out, |b| b.profile);
    out
}

/// Fill the spend fields of the Codex accounts marspot writes from what
/// their rollouts show; the newer of the two readings gives the balance
/// and the cap.  The account's lot, once one is recorded, is its only
/// expiry, inferred, with whose sighting dated it; before that both are
/// unknown.
pub(super) fn enrich(accounts: &mut [Account], views: &[(u8, View)], now: i64) {
    for a in accounts {
        let Some(c) = a.credits.as_mut() else { continue };
        let Some((_, v)) = profile_of(&a.name).and_then(|p| views.iter().find(|(q, _)| *q == p)) else { continue };
        if c.observed_at.is_none_or(|at| v.at > at) {
            (c.balance, c.observed_at, c.cap) = (Some(v.balance), Some(v.at), v.cap.clone());
        }
        c.spending = Some(v.spending(now));
        c.spent_24h = Some(v.spent_24h);
        c.rate_per_h = Some(v.spent_1h);
        c.drops = Some(v.drops.clone());
        c.lots = v.lot.clone().map(|l| vec![l]);
        c.expiry_source = v.lot.as_ref().map(|_| "inferred".to_string());
    }
}

/// The spend fields of a feed's `credits` object, set on `v`; `null`
/// for each unknown.
pub(super) fn wallet_fields(v: &mut Value, c: &Credits) {
    let num = |n: Option<f64>| n.map_or(Value::Null, Value::Num);
    let text = |s: &Option<String>| s.as_deref().map_or(Value::Null, Value::from);
    let flag = |b: Option<bool>| b.map_or(Value::Null, Value::from);
    let lot = |l: &Lot| obj([("amount", Value::Num(l.amount)), ("expires_at", l.expires_at.into()), ("bound", l.bound.as_str().into()), ("seen_by", text(&l.seen_by))]);
    let cap = |c: &Cap| {
        obj([("reached", flag(c.reached)), ("limit", num(c.limit)), ("remaining_percent", num(c.remaining_percent)), ("reached_type", text(&c.reached_type))])
    };
    let drop = |(at, amount): &(i64, f64)| obj([("at", (*at).into()), ("amount", Value::Num(*amount))]);
    v.set("unit", text(&c.unit));
    v.set("observed_at", c.observed_at.map_or(Value::Null, Value::from));
    v.set("spend", text(&c.spend));
    v.set("spending", flag(c.spending));
    v.set("spent_24h", num(c.spent_24h));
    v.set("rate_per_h", num(c.rate_per_h));
    v.set("lots", c.lots.as_ref().map_or(Value::Null, |l| Value::Arr(l.iter().map(lot).collect())));
    v.set("expiry_source", text(&c.expiry_source));
    v.set("cap", c.cap.as_ref().map_or(Value::Null, cap));
    v.set("unexplained_drops", c.drops.as_ref().map_or(Value::Null, |d| Value::Arr(d.iter().map(drop).collect())));
}

/// The spend fields of a feed's `credits` object as `wallet_fields`
/// wrote them, into `c`.
pub(super) fn read_wallet_fields(v: &Value, c: &mut Credits) {
    let num = |v: &Value, k: &str| match v.get(k) {
        Some(Value::Num(n)) => Some(*n),
        _ => None,
    };
    let text = |k: &str| v.str_at(k).map(str::to_string);
    let present = |k: &str| v.get(k).filter(|x| **x != Value::Null);
    (c.unit, c.spend, c.expiry_source) = (text("unit"), text("spend"), text("expiry_source"));
    c.observed_at = v.get("observed_at").and_then(Value::i64);
    c.spending = v.get("spending").and_then(Value::bool);
    (c.spent_24h, c.rate_per_h) = (num(v, "spent_24h"), num(v, "rate_per_h"));
    c.lots = present("lots").map(|l| l.arr().iter().filter_map(Lot::of_feed).collect());
    c.cap = present("cap").map(Cap::of_feed);
    c.drops = present("unexplained_drops").map(|d| d.arr().iter().filter_map(|x| Some((x.get("at")?.i64()?, num(x, "amount")?))).collect());
}

/// The balances of one pass, sampled.
pub(super) fn pass(samples: &mut Samples, codex: &[Account], views: &[(u8, View)], now: i64) {
    let own = own_balances(codex, views);
    match samples.record_wallet("codex", &own, now) {
        Ok(0) => {}
        Ok(rows) => lx_info!("usage.samples.written", "own balances sampled", provider = "codex", rows = rows),
        Err(e) => lx_warn!("usage.samples.write_failed", &e.to_string(), provider = "codex"),
    }
}

#[cfg(test)]
#[path = "credits_tests.rs"]
mod tests;
