//! Codex's accounts in the account model: the feed's windows and its
//! credits object, and the stored resets.
//!
//! The account-wide week is the one the default model spends; the only
//! sub-day window Codex meters constrains Spark alone.  How much of the
//! week a model's own window takes is not known.  Codex takes from the
//! balance without asking once the week is used up.

use marspot::agent_resets::{AccountResets, brings_back};
use marspot::cc_usage::{CcWindow, CxAccount};
use marspot_agent::types::account::{Account, Brings, Grant, Scope, Span, Spend, Unit, Wallet, Window};
use marspot_agent::types::reset::WeekCut;
use marspot_peer::json::Value;

pub(super) const AGENT: &str = "codex";

/// Codex's stored resets of account `profile` in `all`, as grants;
/// `None` when that account's resets were never read.  Each brings back
/// what it says it restores (`codex_full`: the week), and none takes a
/// share of the week off.
pub(super) fn grants(all: &[AccountResets], profile: u8) -> Option<Vec<Grant>> {
    let a = all.iter().find(|a| a.agent == AGENT && a.profile == profile)?;
    let grant = |g: &marspot::agent_resets::Grant| {
        let b = brings_back(g);
        Grant {
            kind: g.kind.clone(),
            brings: Brings { week: b.week, window: b.window, gives_back_week: b.gives_back_week, week_cut: WeekCut::Nothing },
            moves_week: g.moves_weekly_reset,
            requires_limit: g.use_requires_limit,
            starts_at: g.starts_at,
            ends_at: g.ends_at,
            left: g.left,
        }
    };
    Some(a.resets.grants.iter().map(grant).collect())
}

/// What one reading of every Codex account says.
pub(super) struct Read<'a> {
    pub numbers: &'a [u8],
    /// The feed's rows and when it was written.
    pub rows: &'a [CxAccount],
    pub feed_at: i64,
    /// The feed's text, for its credits objects.
    pub body: Option<&'a str>,
    /// Whether the choices read each account the feed covers as turning
    /// panes away.
    pub refused: &'a [(u8, bool)],
    /// The stored resets of each account, where read.
    pub grants: &'a [(u8, Option<Vec<Grant>>)],
}

pub(super) fn named(n: u8) -> String {
    if n == 0 { "Codex".into() } else { format!("Codex {n}") }
}

/// `w` as a window the plan can count; none when the feed gives no
/// length for it, as a window of a guessed length would be counted
/// against the wrong renewal.
fn window(w: &CcWindow, at: i64, now: i64) -> Option<Window> {
    let scope = match w.label.as_str() {
        "astra" => Scope::All,
        "5h" => Scope::Model("spark".into()),
        m => Scope::Model(m.into()),
    };
    let renewed = w.reset.is_some_and(|r| r > 0 && r <= now);
    Some(Window {
        span: Span::of_secs(w.span_secs?),
        scope,
        used: if renewed { Some(0.0) } else { w.util },
        renews_at: w.reset.filter(|r| *r > now),
        observed_at: at,
        inside: None,
    })
}

/// Every account numbered in `r`, as of `now`; one the feed does not
/// cover has no windows and no refusal reading.
pub(super) fn accounts(r: &Read<'_>, now: i64) -> Vec<Account> {
    let credits: Vec<(String, Value)> = r
        .body
        .and_then(|b| marspot_peer::json::parse(b).ok())
        .map(|v| v.get("accounts").map(Value::arr).unwrap_or_default().iter().filter_map(|a| Some((a.str_at("name")?.to_string(), a.get("credits")?.clone()))).collect())
        .unwrap_or_default();
    r.numbers
        .iter()
        .map(|&n| {
            let name = named(n);
            let row = r.rows.iter().find(|a| a.name == name);
            let windows = row.map(|a| a.windows.iter().filter_map(|w| window(w, r.feed_at, now)).collect()).unwrap_or_default();
            let credits = credits.iter().find(|(m, _)| *m == name).map(|(_, c)| c);
            Account {
                agent: AGENT,
                profile: n,
                billing_group: None,
                windows,
                grants: r.grants.iter().find(|(m, _)| *m == n).and_then(|(_, g)| g.clone()),
                wallet: Wallet::of_feed(credits, r.feed_at, Unit::Credits, Spend::Auto),
                refusing: row.and(r.refused.iter().find(|(m, _)| *m == n).map(|(_, x)| *x)),
            }
        })
        .collect()
}

#[cfg(test)]
#[path = "account_tests.rs"]
mod tests;
