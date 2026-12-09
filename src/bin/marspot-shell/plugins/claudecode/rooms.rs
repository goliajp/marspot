//! The feed's rows, as the chooser reads them.
//!
//! A row is what the collector last managed to read, and for an
//! account no pane is using that can be days old: the collector reads
//! an account through the token its profile keeps fresh, and an idle
//! profile's token expires.  On 2026-11-05 two rows were two days
//! behind.  Whatever such a row says about a window whose renewal has
//! since passed is about a week that is over.

use marspot::cc_usage::CcAccount;

use super::quota::{FIVE_HOUR_SPENT, Room};

/// The windows renew at a fixed time each week.
const WEEK: i64 = 7 * 24 * 3600;

/// What the feed says about each candidate, in the caller's order,
/// as of `now` (unix seconds).
pub(super) fn rooms_for(
    profiles: &[u8],
    accounts: &[CcAccount],
    email_of: impl Fn(u8) -> Option<String>,
    now: i64,
) -> Vec<(u8, Room)> {
    profiles
        .iter()
        .map(|&p| {
            let room = email_of(p)
                .and_then(|mail| accounts.iter().find(|a| a.email == mail))
                .map(|a| room_of(a, now))
                .unwrap_or(Room::Unknown);
            (p, room)
        })
        .collect()
}

pub(in crate::plugins) fn room_of(a: &CcAccount, now: i64) -> Room {
    room_from(reading(a, now))
}

/// The room a reading holds.
pub(super) fn room_from(r: Reading) -> Room {
    Room::Known {
        status: r.status,
        util_5h: r.util_5h,
        util_7d: r.util_7d,
        reset_7d: r.reset_7d,
        models: r.models,
        models_measured_at: r.models_measured_at,
        measured_at: r.measured_at,
    }
}

/// What a row says as of `now`, field for field as its room holds it.
pub(super) struct Reading {
    pub status: String,
    pub util_5h: Option<f64>,
    pub util_7d: Option<f64>,
    pub reset_7d: i64,
    pub models: Vec<(String, Option<f64>)>,
    pub models_measured_at: i64,
    pub measured_at: i64,
}

pub(super) fn reading(a: &CcAccount, now: i64) -> Reading {
    let renewed = |reset: i64| reset > 0 && reset <= now;
    // no reading stays none; a reading whose window has ended since
    // is a limit with nothing used
    let util_5h = a.util_5h.map(|u| if a.reset_5h.is_some_and(renewed) { 0.0 } else { u });
    let (util_7d, reset_7d) = match a.reset_7d {
        // `null`: the week has not started, or there is no reading of
        // it; either way it is ranked as a whole week ahead.  Read as
        // 0 it sorted first among accounts by renewal.
        None => (a.util_7d, now + WEEK),
        Some(reset) if renewed(reset) => (Some(0.0), next_renewal(reset, now)),
        Some(reset) => (a.util_7d, reset),
    };
    let models: Vec<(String, Option<f64>)> = a
        .model_limits
        .iter()
        .map(|m| {
            // as for the week: a reset that has passed ends the cap it
            // was given for, with or without a figure beside it
            let util = if m.reset.is_some_and(renewed) { Some(0.0) } else { m.util };
            (m.label.to_ascii_lowercase(), util)
        })
        .collect();
    // a five-hour window turns panes away from its margin on
    let full_before = a.util_5h.is_some_and(|u| u >= FIVE_HOUR_SPENT) || a.util_7d.is_some_and(|u| u >= 1.0) || a.model_limits.iter().any(|m| m.util.is_some_and(|u| u >= 1.0));
    let full_now = util_5h.is_some_and(|u| u >= FIVE_HOUR_SPENT) || util_7d.is_some_and(|u| u >= 1.0) || models.iter().any(|(_, u)| u.is_some_and(|u| u >= 1.0));
    // The collector writes `rejected` when any window is full, the 5h
    // included.  A full window that has renewed since, with nothing
    // else full, is that and nothing else.
    let status = if a.status == "rejected" && full_before && !full_now {
        "allowed".to_string()
    } else {
        a.status.clone()
    };
    Reading {
        status,
        util_5h,
        util_7d,
        reset_7d,
        models,
        // When the feed says the caps were carried, that is when they
        // were measured; otherwise this row's own collection time.
        models_measured_at: a.limits_as_of.unwrap_or(a.collected_at),
        // the older of the windows it holds: one a read did not carry
        // is as old as the read that did
        measured_at: if a.util_5h.is_some() { a.seen_7d().min(a.seen_5h()) } else { a.seen_7d() },
    }
}

pub(in crate::plugins) use marspot_agent::quota::unix_now;

/// The first renewal after `now`, counting whole weeks from one that
/// has passed.
fn next_renewal(passed: i64, now: i64) -> i64 {
    passed + ((now - passed) / WEEK + 1) * WEEK
}

#[cfg(test)]
mod tests {
    use super::*;
    use marspot::cc_usage::CcModelLimit;

    fn row(status: &str, u7: f64, reset7: i64, fable: (f64, Option<i64>)) -> CcAccount {
        CcAccount {
            name: "a".into(),
            email: "a".into(),
            status: status.into(),
            util_5h: None,
            util_7d: Some(u7),
            reset_5h: None,
            reset_7d: (reset7 != 0).then_some(reset7),
            model_limits: vec![CcModelLimit { label: "Fable".into(), util: Some(fable.0), reset: fable.1, span_secs: Some(604_800) }],
            collected_at: 0,
            limits_as_of: None,
            as_of_5h: None,
            as_of_7d: None,
            tier: "default_claude_max_20x".into(),
            login: Default::default(),
            read_at_profile: None,
            account_id: None,
        }
    }

    fn known(r: Room) -> (String, f64, i64, f64) {
        match r {
            Room::Known { status, util_7d, reset_7d, models, .. } => (status, util_7d.expect("a reading"), reset_7d, models[0].1.expect("a reading")),
            Room::Unknown => unreachable!(),
        }
    }

    /// P1 on 2026-11-05: spent, and nobody uses it, so the row is read
    /// no more.  Once its week renews it is somewhere to go, and it
    /// renews again a week later.
    #[test]
    fn a_week_that_has_renewed_since_the_row_was_read_is_empty() {
        let p1 = row("rejected", 1.0, 1_000, (0.74, Some(1_000)));
        assert_eq!(known(room_of(&p1, 999)), ("rejected".into(), 1.0, 1_000, 0.74), "not yet");
        let (status, u7, reset, fable) = known(room_of(&p1, 1_000 + 3_600));
        assert_eq!((status.as_str(), u7, fable), ("allowed", 0.0, 0.0));
        assert_eq!(reset, 1_000 + WEEK);
        assert_eq!(next_renewal(1_000, 1_000 + 2 * WEEK), 1_000 + 3 * WEEK, "two weeks unread");
    }

    /// A model cap renews on its own clock.
    #[test]
    fn a_model_cap_that_has_renewed_is_empty_while_the_week_is_not() {
        let p6 = row("rejected", 0.98, 9_000, (1.0, Some(1_000)));
        let (status, u7, _, fable) = known(room_of(&p6, 2_000));
        assert_eq!((status.as_str(), u7, fable), ("allowed", 0.98, 0.0));
    }

    /// `null` is a week not yet started: it renews last, not first.
    #[test]
    fn a_week_with_no_renewal_time_ranks_as_a_whole_week_ahead() {
        let fresh = row("allowed", 0.0, 0, (0.0, None));
        assert_eq!(known(room_of(&fresh, 5_000)).2, 5_000 + WEEK);
    }

    /// A rejection nothing full explains is kept.
    #[test]
    fn a_rejection_with_no_full_window_is_kept() {
        let odd = row("rejected", 0.5, 9_000, (0.3, Some(9_000)));
        assert_eq!(known(room_of(&odd, 2_000)).0, "rejected");
    }
}
