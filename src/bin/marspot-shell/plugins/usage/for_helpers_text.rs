//! When the accounts that refuse a helper take work again, as text.

use super::Recovery;
use crate::plugins::claudecode::quota::Room;
use crate::plugins::claudecode::quota::helper_pick::{self, Accounts};
use crate::plugins::claudecode::seen::Resets;

/// Which limit turns an account away from a piece of work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::plugins) enum Limit {
    /// Not weighed: the account only says when it takes work again.
    Unknown,
    /// Its usage reading is too old to weigh.
    Stale,
    /// The feed gives no reading of the model there.
    Unread,
    /// The model's quota there is used up.
    UsedUp,
    /// Its login is gone: a person has to log in again.
    Login,
    /// The API refuses it now for another reason.
    Refused,
    /// The stop the caller asked for is reached.
    AskedStop,
}

impl Limit {
    fn words(self) -> &'static str {
        match self {
            Limit::Unknown => "refused",
            Limit::Stale => "usage reading too old",
            Limit::Unread => "no reading",
            Limit::UsedUp => "quota used up",
            Limit::Login => "login needed",
            Limit::Refused => "refused by the API",
            Limit::AskedStop => "at the stop you asked for",
        }
    }
}

/// `quota used up on P1, P2; login needed on P3`: the accounts of `r` by
/// the limit that turns each away.
fn limits_text(r: &[Recovery]) -> String {
    let mut seen: Vec<Limit> = Vec::new();
    for x in r {
        if !seen.contains(&x.limit) {
            seen.push(x.limit);
        }
    }
    let name = |n: u8| if n == 0 { "default".to_string() } else { format!("P{n}") };
    let one = |l: Limit| format!("{} on {}", l.words(), r.iter().filter(|x| x.limit == l).map(|x| name(x.number)).collect::<Vec<_>>().join(", "));
    seen.into_iter().map(one).collect::<Vec<_>>().join("; ")
}

/// When each account of `accounts` takes a helper on `model` again.
pub(super) fn recoveries(accounts: &Accounts, model: Option<&str>, now: i64) -> Vec<Recovery> {
    let none = Resets::default();
    let at = |n: u8, room: &Room| {
        let r = accounts.resets.iter().find(|(h, _)| *h == n).map_or(&none, |(_, r)| r);
        helper_pick::recovers_at(room, r, model, now)
    };
    accounts.rooms.iter().map(|(n, room)| Recovery { number: *n, at: at(*n, room), why: None, limit: Limit::Unknown }).collect()
}

/// `P1 at 2026-11-23T14:00:00+00:00, P2 at an unknown time`.
pub(in crate::plugins) fn recoveries_text(r: &[Recovery]) -> String {
    let one = |x: &Recovery| {
        let name = if x.number == 0 { "default".to_string() } else { format!("P{}", x.number) };
        let when = x.at.map_or_else(|| format!("{name} at an unknown time"), |t| format!("{name} at {}", super::super::feed::iso_utc(t)));
        match &x.why {
            Some(why) => format!("{when} ({why})"),
            None => when,
        }
    };
    r.iter().map(one).collect::<Vec<_>>().join(", ")
}

/// Why no account of `agent` takes work on `model`, each with when it
/// takes work again.
pub(in crate::plugins) fn no_account_text(agent: &str, model: Option<&str>, r: &[Recovery]) -> String {
    let model = model.unwrap_or("the default model");
    match r {
        [] => format!("{agent} has no account on this machine"),
        _ if r.iter().all(|x| x.limit == Limit::Stale) => {
            format!("no {agent} account can take {model} now: every account was skipped, {}; each takes work again: {}", super::gate::stale_words(), recoveries_text(r))
        }
        _ if r.iter().any(|x| x.why.is_some()) => {
            format!("no {agent} account can take {model} now ({}), and no other model is used instead; each takes work again: {}", limits_text(r), recoveries_text(r))
        }
        _ => format!("every {agent} account refuses {model}; they take work again: {}", recoveries_text(r)),
    }
}

/// The soonest known recovery among `r`, as text.
pub(in crate::plugins) fn earliest_text(r: &[Recovery]) -> Option<String> {
    r.iter().filter_map(|x| x.at).min().map(super::super::feed::iso_utc)
}
