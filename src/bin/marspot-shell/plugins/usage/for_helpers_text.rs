//! When the accounts that refuse a helper take work again, as text.

use super::Recovery;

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
        _ if r.iter().any(|x| x.why.is_some()) => {
            format!("no {agent} account can take {model} now, and no other model is used instead; each takes work again: {}", recoveries_text(r))
        }
        _ => format!("every {agent} account refuses {model}; they take work again: {}", recoveries_text(r)),
    }
}

/// The soonest known recovery among `r`, as text.
pub(in crate::plugins) fn earliest_text(r: &[Recovery]) -> Option<String> {
    r.iter().filter_map(|x| x.at).min().map(super::super::feed::iso_utc)
}
