//! What the other agents have left, for the routing table's line.

#[cfg(test)]
thread_local! {
    /// The other agents a test says this machine has, in place of the
    /// ones signed in under its home.
    static GIVEN: std::cell::RefCell<Option<Vec<(&'static str, f64)>>> = const { std::cell::RefCell::new(None) };
}

/// Makes [`others_now`] on this thread read `others` until it is called
/// again with `None`, whatever agents the machine has signed in.
#[cfg(test)]
pub(in crate::plugins::claudecode) fn given(others: Option<Vec<(&'static str, f64)>>) {
    GIVEN.with(|g| *g.borrow_mut() = others);
}

/// The other agents with accounts here, each with what its best open,
/// freshly read account has left of its week, weeks.  Reads their feeds.
pub(in crate::plugins::claudecode) fn others_now(now: i64) -> Vec<(&'static str, f64)> {
    #[cfg(test)]
    if let Some(v) = GIVEN.with(|g| g.borrow().clone()) {
        return v;
    }
    use crate::plugins::handoff::{Agent, signed_in};
    use crate::plugins::claudecode::quota::helper_pick::{Accounts, rooms_scene};
    let best = |a: &Accounts| rooms_scene(&a.rooms, &a.resets, None, now).accounts.iter().filter(|q| q.open && !q.stale).map(|q| q.r).fold(0.0, f64::max);
    let numbers = |agent| signed_in(agent).iter().map(|(n, _)| *n).collect::<Vec<u8>>();
    let (codex, kimi) = (numbers(Agent::Codex), numbers(Agent::Kimi));
    let mut v = Vec::new();
    if !codex.is_empty() {
        v.push(("codex", best(&crate::plugins::usage::for_helpers::codex_accounts(&codex, marspot::cc_usage::read_codex(), now))));
    }
    if !kimi.is_empty() {
        v.push(("kimi", best(&crate::plugins::kimi::accounts::accounts_now(&kimi, now))));
    }
    v
}
