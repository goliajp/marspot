//! The planner's inputs that the shell works out from moments it keeps
//! and that flip with the clock alone: a pane's switches left this week
//! and today (its moves leave the week and the day), the fleet's
//! switches left today (its moves leave the day), a pane attended (its
//! last prompt grows older than `ATTENDED_S`), the feed stale (its last
//! reading grows older than `STALE_FEED_S`).  The shell assembles them
//! with these windows and predicates; a caller that passes the planner
//! only at events and at `due` passes it again at `next_flip` too, since
//! a pass then sees inputs the last one did not.

pub const DAY_S: i64 = 86_400;
pub const WEEK_S: i64 = 7 * DAY_S;
/// A pane written to this recently is attended, seconds.
pub const ATTENDED_S: i64 = 3600;
/// A feed older than this is stale, seconds.
pub const STALE_FEED_S: i64 = 15 * 60;

/// A move made for the reason `word` (a `moved` line's `why=`) counts
/// against the fleet's switches of the day.  The day's cap is about what
/// the owner lives through, so every switch the scheduler chooses counts:
/// today's rule and the executor's switch.  A move that avoids or follows
/// a refusal does not, as the planner counts its own (`exempt`): off an
/// account that is out (`out`), a refused helper's (`helper`), off an
/// account that will not last two hours (`leave_early`), the planner's
/// order that averts a refusal (`EXEMPT_ORDER`).  Counted, a
/// morning of refusals used up the day's allowance and left a renewing
/// account's quota to lapse.  A person's own move by the badge (`badge`)
/// does not count either.
pub fn counts_today(word: &str) -> bool {
    !matches!(word, "badge" | "out" | "helper" | "leave_early" | EXEMPT_ORDER)
}

/// The reason of a move the planner ordered that averts a refusal
/// within two hours (`level2::Switch::exempt`); `plan` the others.
pub const EXEMPT_ORDER: &str = "plan_exempt";

/// The moment `at` counts inside a window of `span` seconds at `now`.
pub fn within(now: i64, at: i64, span: i64) -> bool {
    now - at < span
}

/// The feed last read at `feed_at` is stale at `now`.
pub fn stale(now: i64, feed_at: Option<i64>) -> bool {
    feed_at.is_none_or(|f| now - f > STALE_FEED_S)
}

/// The first moment after `now` at which one of these inputs flips:
/// `pane_moves`, every pane's moves (counted over the week and the day);
/// `fleet_moves`, the fleet's moves of the day; `prompts`, each pane's
/// last prompt; `feed_at`, the feed's last reading.
pub fn next_flip(now: i64, pane_moves: impl IntoIterator<Item = i64>, fleet_moves: impl IntoIterator<Item = i64>, prompts: impl IntoIterator<Item = i64>, feed_at: Option<i64>) -> Option<i64> {
    // a moment inside a window leaves it at `at + span`
    let leaves = |at: i64, span: i64| within(now, at, span).then_some(at + span);
    let moves = pane_moves.into_iter().flat_map(|at| [leaves(at, WEEK_S), leaves(at, DAY_S)]);
    let fleet = fleet_moves.into_iter().map(|at| leaves(at, DAY_S));
    let attended = prompts.into_iter().map(|at| leaves(at, ATTENDED_S));
    let feed = feed_at.filter(|_| !stale(now, feed_at)).map(|f| f + STALE_FEED_S + 1);
    moves.chain(fleet).chain(attended).flatten().chain(feed).filter(|t| *t > now).min()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each moment `next_flip` names is the first at which the inputs read
    /// otherwise than at `now`.
    #[test]
    fn sched_drive_clock_every_switch_the_scheduler_chooses_counts_against_the_day() {
        use crate::quota::replay::Why;
        for why in Why::ALL {
            assert_eq!(counts_today(why.word()), why.resting() && why != Why::LeaveEarly, "{why:?}");
        }
        assert!(!counts_today("helper"), "a refused helper's move");
        assert!(!counts_today("leave_early"), "a move off an account that will not last two hours");
        assert!(!counts_today(EXEMPT_ORDER) && counts_today("plan"), "the planner's orders as the planner counts them");
        assert!(!counts_today("out"), "a forced move off an account that is out");
        assert!(!counts_today("badge"), "a person's own move");
    }

    #[test]
    fn sched_drive_clock_flips_are_where_the_inputs_first_read_otherwise() {
        let now = 1_000_000;
        let (pane, fleet, prompts, feed) = ([now - WEEK_S + 50, now - DAY_S + 700, now - 10], [now - DAY_S + 300], [now - ATTENDED_S + 90], Some(now - 60));
        let read = |t: i64| {
            let w: usize = pane.iter().filter(|a| within(t, **a, WEEK_S)).count();
            let d: usize = pane.iter().filter(|a| within(t, **a, DAY_S)).count();
            let f: usize = fleet.iter().filter(|a| within(t, **a, DAY_S)).count();
            let att = prompts.iter().any(|a| within(t, *a, ATTENDED_S));
            (w, d, f, att, stale(t, feed))
        };
        let mut t = now;
        let mut seen = Vec::new();
        while let Some(next) = next_flip(t, pane, fleet, prompts, feed) {
            assert!(read(next - 1) == read(t) && read(next) != read(t), "at {next}: {:?} / {:?}", read(next - 1), read(next));
            seen.push(next - now);
            t = next;
        }
        assert_eq!(seen, vec![50, 90, 300, 700, STALE_FEED_S + 1 - 60, DAY_S - 10, WEEK_S - DAY_S + 700, WEEK_S - 10]);
        assert_eq!(next_flip(now, [], [], [], None), None, "a feed never read stays stale");
    }
}
