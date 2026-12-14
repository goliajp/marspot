//! Whether a Codex helper may spend an account's paid credits, and what
//! its caller is told when they are all that is left and it may not.

use std::path::{Path, PathBuf};

use marspot::settings::SchedCredits;
use marspot::ui::strings::{Msg, t};

use super::{Limit, Recovery, codex, codex_accounts, feed_model, recoveries, recoveries_text};
use crate::plugins::claudecode::rooms::unix_now;
use crate::plugins::handoff::Agent;

/// What a piece of work may do where only paid credits are left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::plugins) enum Credits {
    /// It never spends them, whatever the setting says.
    Never,
    /// It would, and the setting does not allow it.
    Held,
    Allowed,
}

impl Credits {
    /// For a Codex helper under the setting `s`.
    pub(in crate::plugins) fn of(s: SchedCredits) -> Credits {
        if s.places_on_credits() { Credits::Allowed } else { Credits::Held }
    }
}

/// Mark those of `r` whose account has credits that would take the work.
pub(super) fn mark(r: &mut [Recovery], homes: &[(u8, PathBuf)], model: Option<&str>, now: i64) {
    let Ok(body) = std::fs::read_to_string(marspot::cc_usage::own_codex_feed_path()) else { return };
    let paid = codex::on_credits(&body, homes, model, now);
    for x in r {
        x.credits = paid.iter().any(|(n, _)| *n == x.number);
    }
}

/// Account `n` of `agent` where a helper on it would run on credits the
/// setting holds, for an account no rule picked: one asked for by its
/// number, or the only one there is.
pub(in crate::plugins) fn held_on(agent: Agent, n: u8, home: &Path, model: Option<&str>, credits: Credits) -> Option<Recovery> {
    if agent != Agent::Codex || credits != Credits::Held {
        return None;
    }
    let now = unix_now();
    let model = feed_model(agent, model);
    let mut r = recoveries(&codex_accounts(&[n], marspot::cc_usage::read_codex(), now), model.as_deref(), now);
    mark(&mut r, &[(n, home.to_path_buf())], model.as_deref(), now);
    let r = r.pop().filter(|r| r.credits)?;
    Some(Recovery { why: Some("no plan allowance is left there for a helper".into()), limit: Limit::UsedUp, ..r })
}

/// Why account `r`, asked for by its number, is refused.
pub(in crate::plugins) fn held_there_text(agent: &str, model: Option<&str>, r: &Recovery) -> String {
    let one = std::slice::from_ref(r);
    format!("that {agent} account does not take {} now; it takes work again: {}{}", model.unwrap_or("the default model"), recoveries_text(one), held_text(one))
}

/// After a refusal: that the credits of the marked accounts of `r` would
/// take the work, where a person allows it, and that it is theirs to
/// allow; empty where none is marked.
pub(in crate::plugins) fn held_text(r: &[Recovery]) -> String {
    let on: Vec<String> = r.iter().filter(|x| x.credits).map(|x| if x.number == 0 { "default".into() } else { format!("P{}", x.number) }).collect();
    if on.is_empty() {
        return String::new();
    }
    format!(
        ". Only paid credits are left ({}), and a helper spends those only after the person has chosen \"{last}\" or \"{free}\" for \"{row}\" in Marspot's Settings; neither is chosen now. That choice is the person's: tell them, and do not change the setting yourself",
        on.join(", "),
        last = t(Msg::CreditsLast),
        free = t(Msg::CreditsFree),
        row = t(Msg::CodexSchedCredits),
    )
}
