//! When the accounts that refuse a helper take work again, as text.

use marspot_agent::quota::allowance::{self, Out};
use marspot_agent::quota::room::{FIVE_HOUR_SPENT, WINDOW_SPENT, same_model};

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
    /// Nothing reads its usage: there will be no reading.
    Unreadable,
    /// The model's quota there is used up.
    UsedUp,
    /// Its login is gone: a person has to log in again.
    Login,
    /// The API refuses it now for another reason.
    Refused,
    /// The stop the caller asked for is reached.
    AskedStop,
    /// Under the highest stop, but the room under it is taken by the
    /// helpers and runs marspot placed there.
    Booked,
    /// Its week has room, but nothing would stop the work before it is
    /// used up and paid credits would be left to pay.
    NoStop,
}

impl Limit {
    fn words(self) -> &'static str {
        match self {
            Limit::Unknown => "refused",
            Limit::Stale => "usage reading too old",
            Limit::Unread => "no reading",
            Limit::Unreadable => "usage not readable",
            Limit::UsedUp => "quota used up",
            Limit::Login => "login needed",
            Limit::Refused => "refused by the API",
            Limit::AskedStop => "at the stop you asked for",
            Limit::Booked => "room under 95% taken by helpers/runs marspot placed",
            Limit::NoStop => "no stop before paid credits",
        }
    }
}

/// Which limit `o` is on `room`, and why as words: the caller's own stop
/// where it `asked` one; past the default stop, quota used up at the
/// highest stop, or the room under it `booked` by marspot's own work.
pub(super) fn limit_why(o: &Out, room: Option<&Room>, model: Option<&str>, asked: bool, booked: bool) -> (Limit, String) {
    let name = model.unwrap_or("the default model");
    let most = allowance::STOP_MOST * 100.0;
    match o {
        Out::Unread => (Limit::Unread, o.why(name)),
        Out::Stale(_) => (Limit::Stale, o.why(name)),
        Out::Refused(w) if w == "auth_error" => (Limit::Login, format!("it needs a login ({w})")),
        Out::Refused(w) if w == "spent" => (Limit::UsedUp, spent_words(room, model)),
        Out::Refused(_) => (Limit::Refused, o.why(name)),
        Out::AtStop { .. } | Out::Short { .. } if asked => (Limit::AskedStop, format!("{}, with the stop you asked for", o.why(name))),
        Out::AtStop { .. } | Out::Short { .. } if booked => {
            (Limit::Booked, format!("{}: the room under {most:.0}% is taken by helpers/runs marspot placed there", o.why(name)))
        }
        // a helper stops at the highest stop, so at or past it there is nothing for it to run on
        Out::AtStop { .. } | Out::Short { .. } => (Limit::UsedUp, format!("{}: past the {most:.0}% any helper runs to, its quota for {name} is used up", o.why(name))),
    }
}

/// `its 5-hour window is used up`: the windows of `room` that make it
/// refuse `model` as spent.
fn spent_words(room: Option<&Room>, model: Option<&str>) -> String {
    let Some(Room::Known { util_5h, util_7d, models, .. }) = room else { return "its quota is used up".into() };
    let mut w: Vec<String> = Vec::new();
    if util_5h.is_some_and(|u| u >= FIVE_HOUR_SPENT) {
        w.push("5-hour window".into());
    }
    if util_7d.is_some_and(|u| u >= WINDOW_SPENT) {
        w.push("7-day window".into());
    }
    let cap = model.map(str::to_ascii_lowercase).and_then(|m| models.iter().find(|(l, u)| same_model(&m, l) && u.is_some_and(|u| u >= WINDOW_SPENT)).map(|(l, _)| l.clone()));
    w.extend(cap.map(|l| format!("{l} cap")));
    match w.len() {
        0 => "its quota is used up".into(),
        1 => format!("its {} is used up", w[0]),
        _ => format!("its {} are used up", w.join(" and ")),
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
    accounts.rooms.iter().map(|(n, room)| Recovery { number: *n, at: at(*n, room), why: None, limit: Limit::Unknown, credits: false }).collect()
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
/// takes work again, and that paid credits are held where they are all
/// that is left.
pub(in crate::plugins) fn no_account_text(agent: &str, model: Option<&str>, r: &[Recovery]) -> String {
    refusal_text(agent, model, r) + &super::credits::held_text(r)
}

fn refusal_text(agent: &str, model: Option<&str>, r: &[Recovery]) -> String {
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
