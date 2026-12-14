//! The Codex profiles as the helpers' pick weighs them, from the Codex
//! usage feed.

use marspot::cc_usage::CxAccount;

use crate::plugins::claudecode::quota::Room;
use crate::plugins::claudecode::quota::helper_pick::Accounts;
use crate::plugins::claudecode::seen::Resets;

/// The Codex profiles `numbers` by the Codex feed.  Its account-wide
/// weekly is the week; each other bucket is a model's own cap, with
/// the five-hour bucket, which meters Spark alone, folded into Spark's.
pub(in crate::plugins) fn codex_accounts(numbers: &[u8], usage: Option<marspot::cc_usage::CodexUsage>, now: i64) -> Accounts {
    let feed_at = usage.as_ref().map_or(0, |u| u.generated_at);
    let rows = usage.map(|u| u.accounts).unwrap_or_default();
    let named = |n: u8| if n == 0 { "Codex".to_string() } else { format!("Codex {n}") };
    let mut accounts = Accounts { feed_at, ..Accounts::default() };
    for &n in numbers {
        let row = rows.iter().find(|a| a.name == named(n));
        accounts.rooms.push((n, row.map_or(Room::Unknown, |a| codex_room(a, feed_at, now))));
        accounts.resets.push((n, row.map(codex_resets).unwrap_or_default()));
    }
    accounts
}

fn codex_room(a: &CxAccount, measured_at: i64, now: i64) -> Room {
    let window = |label: &str| a.windows.iter().find(|w| w.label == label);
    let live = |w: &marspot::cc_usage::CcWindow| if w.reset.is_some_and(|r| r > 0 && r <= now) { Some(0.0) } else { w.util };
    let week = window("astra");
    let five = window("5h").and_then(live);
    let models = a
        .windows
        .iter()
        .filter(|w| w.label != "astra" && w.label != "5h")
        .map(|w| {
            let util = live(w);
            let util = if w.label == "spark" { five.map_or(util, |f| Some(util.map_or(f, |u| u.max(f)))) } else { util };
            (w.label.clone(), util)
        })
        .collect();
    Room::Known {
        status: a.status.clone(),
        util_5h: None,
        util_7d: week.and_then(live),
        reset_7d: week.and_then(|w| w.reset).filter(|r| *r > now).unwrap_or(now + 7 * 86_400),
        models,
        models_measured_at: measured_at,
        measured_at,
    }
}

fn codex_resets(a: &CxAccount) -> Resets {
    let window = |label: &str| a.windows.iter().find(|w| w.label == label);
    // Spark's cap is whichever of its two windows is fuller
    let five = window("5h");
    let spark_by_five = |w: &marspot::cc_usage::CcWindow| five.is_some_and(|f| f.util.unwrap_or(0.0) >= w.util.unwrap_or(0.0));
    let models = a
        .windows
        .iter()
        .filter(|w| w.label != "astra" && w.label != "5h")
        .filter_map(|w| {
            let by = if w.label == "spark" && spark_by_five(w) { five? } else { w };
            Some((w.label.clone(), by.reset?))
        })
        .collect();
    let reset = |label: &str| window(label).and_then(|w| w.reset).unwrap_or(0);
    Resets { five_hour: 0, week: reset("astra"), models }
}

/// Pick among the helper's candidate homes using the current provider
/// wallet: the account whose credits run out first, where an end is
/// known, then the one with the fewest helpers placed.
pub(super) fn credit_profile(body: &str, homes: &[(u8, std::path::PathBuf)], model: Option<&str>, placed: &super::Placed, now: i64) -> Option<u8> {
    on_credits(body, homes, model, now).into_iter().map(|(n, end)| (end, placed.count(n), n)).min().map(|(_, _, n)| n)
}

/// The accounts of `homes` with no plan left for a helper that would go
/// on spending credits, each with when those end.
pub(super) fn on_credits(body: &str, homes: &[(u8, std::path::PathBuf)], model: Option<&str>, now: i64) -> Vec<(u8, i64)> {
    use marspot_agent::types::account::{Spend, Unit, Wallet};
    use crate::plugins::allocation::{allowance::STALE_S, room::same_model};

    let Some(feed) = marspot::cc_usage::parse_codex(body) else { return Vec::new() };
    let Ok(data) = marspot_peer::json::parse(body) else { return Vec::new() };
    let rows = data.get("accounts").map_or(&[][..], |v| v.arr());
    homes.iter().filter_map(|(n, _)| {
        let name = if *n == 0 { "Codex".to_string() } else { format!("Codex {n}") };
        let row = feed.accounts.iter().find(|a| a.name == name)?;
        let Room::Known { status, models, util_7d: Some(week), .. } = codex_room(row, feed.generated_at, now) else { return None };
        if !matches!(status.as_str(), "allowed" | "allowed_warning" | "rejected" | "paying")
            || week < crate::plugins::allocation::allowance::STOP_MOST || now.saturating_sub(feed.generated_at) > STALE_S
            || models.iter().any(|(label, used)| model.is_some_and(|m| same_model(m, label)) && used.is_none_or(|u| u >= 1.0)) {
            return None;
        }
        let raw = rows.iter().find(|r| r.str_at("name") == Some(&name))?;
        let wallet = Wallet::of_feed(raw.get("credits"), feed.generated_at, Unit::Credits, Spend::Auto)?;
        if wallet.enabled != Some(true) || wallet.spend != Spend::Auto || now.saturating_sub(wallet.observed_at) > STALE_S
            || !(wallet.unlimited == Some(true) || wallet.balance.is_some_and(|b| b > 0.0))
            || wallet.cap.as_ref().is_some_and(|c| c.reached == Some(true) || c.remaining_percent.is_some_and(|p| p <= 0.0) || c.reached_type.is_some()) {
            return None;
        }
        Some((*n, known_end(&wallet).unwrap_or(i64::MAX)))
    }).collect()
}

/// When the first of `w`'s lots with credits left ends, where the end
/// was read from the provider or written by hand.  An end inferred from
/// when the balance was first seen is only the latest it can be, and
/// orders nothing.
pub(super) fn known_end(w: &marspot_agent::types::account::Wallet) -> Option<i64> {
    use marspot_agent::types::account::{Expiry, ExpirySource};
    if !matches!(w.expiry_source, ExpirySource::Api | ExpirySource::Manual) {
        return None;
    }
    let Expiry::Known(lots) = &w.lots else { return None };
    lots.iter().filter(|l| l.bound != "latest" && l.amount > 0.0).map(|l| l.expires_at).min()
}
