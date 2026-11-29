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
