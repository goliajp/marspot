//! A Codex account's stored resets, read without asking anything new:
//! the `rateLimitResetCredits` part of the `account/rateLimits/read`
//! answer the collector already gets.  Each credit is one grant.

use marspot::agent_resets::{Grant, Resets};
use marspot_peer::json::Value;

use super::codex::Replies;

/// What one credit brings back, by plan: the main allowance, which on
/// Plus is the five-hour window and the week, on Pro the week.
fn restores(plan: &str) -> Vec<String> {
    let windows: &[&str] = if plan.eq_ignore_ascii_case("plus") { &["five_hour", "seven_day"] } else { &["seven_day"] };
    windows.iter().map(|w| w.to_string()).collect()
}

fn credit_grant(plan: &str, left: u32, starts_at: Option<i64>, ends_at: Option<i64>, unavailable: Option<&str>) -> Grant {
    Grant {
        kind: "codex_full".into(),
        restores: restores(plan),
        moves_weekly_reset: true,
        left: Some(left),
        total: Some(1),
        usable_now: unavailable.is_some().then_some(false),
        use_requires_limit: Some(false),
        unavailable_reason: unavailable.map(str::to_string),
        starts_at,
        ends_at,
        ..Grant::default()
    }
}

/// The resets in one app-server's answers, or `None` when the answer
/// to the limits request carries no credit list.
pub(crate) fn of_replies(replies: &Replies, now: i64) -> Option<Resets> {
    let result = replies.limits.as_ref()?.get("result")?;
    let credits = result.get("rateLimitResetCredits").filter(|c| **c != Value::Null)?;
    let plan = replies
        .account
        .as_ref()
        .and_then(|a| a.at(&["result", "account", "planType"]))
        .or(result.at(&["rateLimits", "planType"]))
        .and_then(Value::str)
        .unwrap_or_default();
    let grants = credits
        .get("credits")
        .map(Value::arr)
        .unwrap_or_default()
        .iter()
        .filter_map(|c| {
            let (left, unavailable) = match c.str_at("status")? {
                "available" => (1, None),
                "redeeming" => (0, Some("redeeming")),
                _ => return None,
            };
            Some(credit_grant(plan, left, c.get("grantedAt").and_then(Value::i64), c.get("expiresAt").and_then(Value::i64), unavailable))
        })
        .collect();
    let mut r = Resets { grants, ..Resets::none(now, "app_server") };
    r.eligible = Some(true);
    // a count without the list behind it: unknown credits, no end
    let count = credits.get("availableCount").and_then(Value::i64).and_then(|n| u32::try_from(n).ok()).unwrap_or(0);
    for _ in r.left_total()..count {
        r.grants.push(credit_grant(plan, 1, None, None, None));
    }
    Some(r)
}

#[cfg(test)]
#[path = "codex_resets_tests.rs"]
mod tests;
