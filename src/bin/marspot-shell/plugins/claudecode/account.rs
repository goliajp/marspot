//! Claude's accounts in the account model, from one usage feed row.
//!
//! Windows: the five hours where the row reads them, the week, and one
//! weekly window per model cap, Fable's inside the week; a renewal that
//! has passed reads as nothing used, as the choices read it.  The paid
//! balance is the account's extra usage in dollars: switched on it is
//! spent without asking, switched off the account is refused at its
//! limit.  Whether the account turns panes away now is the choices' own
//! reading of the row.

use marspot::agent_resets::{AccountResets, brings_back};
use marspot::cc_usage::CcAccount;
use marspot_agent::types::account::{Account, Brings, Grant, Inside, Scope, Span, Spend, Unit, Wallet, Window};
use marspot_agent::types::reset::WeekCut;
use marspot_peer::json::Value;

use super::fable_need::FABLE;
use super::rooms::{reading, room_from};

pub(super) const AGENT: &str = "claude";

/// A cap label naming Fable: either name a prefix of the other, as the
/// badge says `fable-5` and the feed `fable`.
fn is_fable(label: &str) -> bool {
    FABLE.starts_with(label) || label.starts_with(FABLE)
}

/// Account `profile` as row `a` reads it at `now`; `credits` is the
/// row's `credits` object, `grants` its stored resets where read, and
/// `fable_kappa` how much of the week a full Fable window takes.
pub(super) fn account(profile: u8, a: &CcAccount, credits: Option<&Value>, grants: Option<Vec<Grant>>, fable_kappa: f64, now: i64) -> Account {
    let r = reading(a, now);
    let mut windows = Vec::new();
    if a.util_5h.is_some() || a.reset_5h.is_some() {
        let renews_at = a.reset_5h.filter(|t| *t > now);
        windows.push(Window { span: Span::FiveHour, scope: Scope::All, used: r.util_5h, renews_at, observed_at: r.measured_at, inside: None });
    }
    let renews_at = a.reset_7d.map(|_| r.reset_7d);
    windows.push(Window { span: Span::Week, scope: Scope::All, used: r.util_7d, renews_at, observed_at: r.measured_at, inside: None });
    for ((label, used), m) in r.models.iter().zip(&a.model_limits) {
        windows.push(Window {
            span: Span::Week,
            scope: Scope::Model(label.clone()),
            used: *used,
            renews_at: m.reset.filter(|t| *t > now),
            observed_at: r.models_measured_at,
            inside: Some(Inside { parent: Span::Week, kappa: is_fable(label).then_some(fable_kappa) }),
        });
    }
    let wallet = Wallet::of_feed(credits, a.collected_at, Unit::Usd, Spend::Unknown).map(|mut w| {
        if w.spend == Spend::Unknown {
            w.spend = match w.enabled {
                Some(true) => Spend::Auto,
                Some(false) => Spend::Off,
                None => Spend::Unknown,
            };
        }
        w
    });
    Account { agent: AGENT, profile, billing_group: None, windows, grants, wallet, refusing: Some(room_from(r).refused_for(None)) }
}

/// Claude's stored resets of account `profile` in `all`, as grants;
/// `None` when that account's resets were never read, which is not an
/// account with none.  `claude_full` brings back the week and the Fable
/// window, `claude_fable` the Fable window and a share of the week's
/// usage; any other, the CLI's weekly five-hour `session` among them,
/// brings back what it says it restores.
pub(super) fn grants(all: &[AccountResets], profile: u8) -> Option<Vec<Grant>> {
    let a = all.iter().find(|a| a.agent == AGENT && a.profile == profile)?;
    let grant = |g: &marspot::agent_resets::Grant| {
        let b = brings_back(g);
        Grant {
            kind: g.kind.clone(),
            brings: Brings { week: b.week, window: b.window, gives_back_week: b.gives_back_week, week_cut: b.week_share.map_or(WeekCut::Nothing, WeekCut::ShareOfUsed) },
            moves_week: g.moves_weekly_reset,
            requires_limit: g.use_requires_limit,
            starts_at: g.starts_at,
            ends_at: g.ends_at,
            left: g.left,
        }
    };
    Some(a.resets.grants.iter().map(grant).collect())
}

#[cfg(test)]
#[path = "account_tests.rs"]
mod tests;
