//! Whether a Codex helper may spend an account's paid credits, and what
//! its caller is told when they are all that is left and it may not.

use std::path::PathBuf;

use marspot::settings::SchedCredits;
use marspot::ui::strings::{Msg, t};

use super::{Limit, Recovery, Want, codex, codex_accounts, feed_model, recoveries, recoveries_text};
use crate::plugins::allocation::RHO0;
use marspot_agent::quota::allowance::STOP_MOST;
use crate::plugins::codex::{Pays, Spendable};
use crate::plugins::claudecode::rooms::unix_now;
use crate::plugins::handoff::Agent;

/// What a piece of work may do where only paid credits are left.  Only
/// Codex accounts are ever weighed for it: on another agent's work the
/// value has no effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::plugins) enum Credits {
    /// A person chose that helpers may spend them.
    Allowed,
    /// Nobody chose so: a Codex start is refused where it would spend them.
    Held,
    /// A person's own pane the keeper opens again: it goes where it went
    /// before the setting existed, never refused for credits and never
    /// placed on them.
    Kept,
}

impl Credits {
    /// For a helper or a run under the setting `s`.
    pub(in crate::plugins) fn of(s: SchedCredits) -> Credits {
        if s.places_on_credits() { Credits::Allowed } else { Credits::Held }
    }

    /// For a helper or a run under the setting in force.
    pub(in crate::plugins) fn now() -> Credits {
        Credits::of(marspot::settings::get().sched.credits)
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

/// Account `n` of `agent` where work as `want` says could run on paid
/// credits it may not spend, for an account no rule weighed: one asked
/// for by its number, a resumed conversation's, or the only one there
/// is.  Work whose credits are held passes only on an account known to
/// leave them alone: a fresh week reading with enough left for its
/// hours, or a balance of 0.  Work whose stop nothing watches (a run, a
/// kept pane opened again) passes only on the second: a week with room
/// now can still be used up and go on to paid credits.
pub(in crate::plugins) fn held_on(agent: Agent, n: u8, model: Option<&str>, want: &Want) -> Option<Recovery> {
    if agent != Agent::Codex || want.credits != Credits::Held {
        return None;
    }
    let now = unix_now();
    let body = std::fs::read_to_string(marspot::cc_usage::own_codex_feed_path()).ok();
    let (limit, why) = match crate::plugins::codex::would_pay(body.as_deref(), n, want.hours, RHO0, now, super::super::codex::polled(n)) {
        Some((pays, why)) => (limit_of(pays), why),
        // the stop a week with room would give it is never looked at again
        None if want.stop_unwatched() && crate::plugins::codex::wallet(body.as_deref(), n, now) != Spendable::No => {
            (Limit::NoStop, "nothing would stop the work there before its week is used up, and its credits are not read as unable to pay".to_string())
        }
        None => return None,
    };
    let model = feed_model(agent, model);
    let usage = body.as_deref().and_then(marspot::cc_usage::parse_codex);
    let r = recoveries(&codex_accounts(&[n], usage, now), model.as_deref(), now).into_iter().next()?;
    Some(Recovery { why: Some(why), limit, credits: true, ..r })
}

fn limit_of(pays: Pays) -> Limit {
    match pays {
        Pays::Unread => Limit::Unread,
        Pays::Unreadable => Limit::Unreadable,
        Pays::Stale => Limit::Stale,
        Pays::Week => Limit::UsedUp,
    }
}

/// The stop work as `want` says runs to on account `n` of `agent`, where
/// it would otherwise run to `stop`.  A start whose credits are held
/// that passed on the week it has left can still use that week up and
/// go on to paid credits, so it stops below the end of the week: at
/// [`STOP_MOST`], or the stop asked where that is lower.  Only a wallet
/// read fresh that cannot pay leaves it as it is.
pub(in crate::plugins) fn held_stop(agent: Agent, n: u8, want: &Want, stop: Option<f64>) -> Option<f64> {
    if agent != Agent::Codex || want.credits != Credits::Held {
        return stop;
    }
    let body = std::fs::read_to_string(marspot::cc_usage::own_codex_feed_path()).ok();
    if crate::plugins::codex::wallet(body.as_deref(), n, unix_now()) == Spendable::No {
        return stop;
    }
    Some(stop.map_or(STOP_MOST, |s| s.min(STOP_MOST)))
}

/// Why account `r`, asked for by its number, is refused.
pub(in crate::plugins) fn held_there_text(agent: &str, model: Option<&str>, r: &Recovery) -> String {
    let one = std::slice::from_ref(r);
    format!("that {agent} account does not take {} now; it takes work again: {}{}", model.unwrap_or("the default model"), recoveries_text(one), held_text(one))
}

/// After a refusal: that the work could run on the paid credits of the
/// marked accounts of `r`, where a person allows it, and that it is
/// theirs to allow; empty where none is marked.
///
/// An account whose usage marspot cannot read is never weighed again, so
/// it is named apart: a helper starts there only once the person chose.
pub(in crate::plugins) fn held_text(r: &[Recovery]) -> String {
    let label = |x: &Recovery| if x.number == 0 { "default".to_string() } else { format!("P{}", x.number) };
    let names = |blind: bool| r.iter().filter(|x| x.credits && (x.limit == Limit::Unreadable) == blind).map(label).collect::<Vec<_>>();
    let (on, blind) = (names(false), names(true));
    let (last, free, row) = (t(Msg::CreditsLast), t(Msg::CreditsFree), t(Msg::CodexSchedCredits));
    let mut out = String::new();
    if !on.is_empty() {
        out += &format!(
            ". A helper could run on paid credits there ({}), and a helper spends those only after the person has chosen \"{last}\" or \"{free}\" for \"{row}\" in Marspot's Settings; neither is chosen now",
            on.join(", ")
        );
    }
    if !blind.is_empty() {
        out += &format!(
            ". Marspot cannot read the usage of {}, so it cannot rule out paid credits there, and a helper starts there only after the person has chosen \"{last}\" or \"{free}\" for \"{row}\" in Marspot's Settings; neither is chosen now",
            blind.join(", ")
        );
    }
    if !out.is_empty() {
        out += ". That choice is the person's: tell them, and do not change the setting yourself";
    }
    out
}

/// Codex usage feeds for the tests of what a start may do with credits.
#[cfg(test)]
pub(in crate::plugins) mod fixture {
    use crate::plugins::claudecode::rooms::unix_now;
    use crate::plugins::usage::iso_utc;

    /// A wallet that would pay: switched on, spending by itself, with a
    /// balance, read `age` seconds ago.
    pub(in crate::plugins) fn spendable(age: i64) -> String {
        format!(r#"{{"enabled":true,"balance":12,"spend":"auto","observed_at":{}}}"#, unix_now() - age)
    }

    /// The row of account `name` (`Codex`, `Codex 2`), its week `used`
    /// as read `age` seconds ago, with `credits`: a wallet, or `null`.
    pub(in crate::plugins) fn row(name: &str, age: i64, used: f64, credits: &str) -> String {
        let status = if used >= 1.0 { "rejected" } else { "allowed" };
        let at = iso_utc(unix_now() - age);
        format!(r#"{{"name":"{name}","status":"{status}","utilization_7d":{used},"reset_7d":99999999999,"collected_at":"{at}","credits":{credits}}}"#)
    }

    /// A codex home at `dir` with a CLI as codex's own installer lays one
    /// out, which is what the usage collector reads an account through.
    pub(in crate::plugins) fn install_cli(dir: &std::path::Path) {
        let pkg = dir.join("packages/standalone");
        std::fs::create_dir_all(&pkg).unwrap();
        std::os::unix::fs::symlink(pkg.join("releases/0.171.0-aarch64-apple-darwin"), pkg.join("current")).unwrap();
    }

    /// The feed of `rows`, written now.
    pub(in crate::plugins) fn write(rows: &[String]) {
        let feed = marspot::cc_usage::own_codex_feed_path();
        std::fs::create_dir_all(feed.parent().unwrap()).unwrap();
        let at = iso_utc(unix_now());
        std::fs::write(&feed, format!(r#"{{"generated_at":"{at}","accounts":[{}]}}"#, rows.join(","))).unwrap();
    }
}

#[cfg(test)]
#[path = "for_helpers_credits_tests.rs"]
mod tests;
