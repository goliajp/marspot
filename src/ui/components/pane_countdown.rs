//! The card over a pane marspot is about to move to another account:
//! where it goes and in how many seconds, why, and how to stay.  Drawn
//! as the busy card is (`pane_busy::paint_pane_busy`): centred, opaque,
//! sizes from the cell and `chrome::px`, the same at every display
//! scale.  The seconds are whole and drawn again only when they change.

use super::pane_busy::{line, Role};
use crate::shell_proto::{CountdownReason, PaneCountdown};
use crate::ui::strings::{self, t, Arg, Msg};

/// Seconds left of a count that started at `started_ms` and runs
/// `secs`, at wall clock `now_ms`, rounded up: it reads 5 from the
/// start and 1 in its last second.
pub fn secs_left(started_ms: u64, secs: u8, now_ms: u64) -> u64 {
    let ends = started_ms + secs as u64 * 1000;
    ends.saturating_sub(now_ms).div_ceil(1000)
}

/// Why the pane moves, by the rule's row that moves it.
fn why(c: &PaneCountdown) -> String {
    let (from, to) = (c.from.as_str(), c.to.as_str());
    strings::text(match c.reason() {
        CountdownReason::Out => Arg::CountdownOut(from),
        CountdownReason::LoggedOut => Arg::CountdownLoggedOut(from),
        CountdownReason::Short => Arg::CountdownShort(from),
        CountdownReason::Moved => Arg::WhyAccountMoved { from, to },
    })
}

/// The card's text for `c` counting from `started_ms` (the core's own
/// start, which typing puts later), at wall clock `now_ms`; each line
/// starts with its role.
pub fn countdown_text(c: &PaneCountdown, started_ms: u64, now_ms: u64) -> String {
    let mut out = String::new();
    let secs = secs_left(started_ms, c.secs, now_ms);
    line(&mut out, Role::Head, &strings::text(Arg::CountdownHead { secs, to: &c.to }));
    line(&mut out, Role::Detail, &why(c));
    line(&mut out, Role::Foot, t(Msg::CountdownCancelHint));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(row: &str) -> PaneCountdown {
        PaneCountdown { started_ms: 10_000, secs: 5, latest_ms: 70_000, row: row.into(), from: "P6".into(), to: "P9".into() }
    }

    #[test]
    fn the_seconds_count_down_from_five_to_one_and_stop_at_zero() {
        let left: Vec<u64> = [10_000, 10_001, 11_000, 14_000, 14_999, 15_000, 99_000].iter().map(|n| secs_left(10_000, 5, *n)).collect();
        assert_eq!(left, vec![5, 5, 4, 1, 1, 0, 0]);
    }

    #[test]
    fn the_card_says_where_why_and_how_to_stay() {
        let text = countdown_text(&sample("A1"), 10_000, 12_500);
        assert!(text.contains(&strings::text(Arg::CountdownHead { secs: 3, to: "P9" })), "{text:?}");
        assert!(text.contains(&strings::text(Arg::CountdownOut("P6"))), "{text:?}");
        assert!(text.ends_with(t(Msg::CountdownCancelHint)), "{text:?}");
        assert!(countdown_text(&sample("A2"), 10_000, 10_000).contains(&strings::text(Arg::CountdownLoggedOut("P6"))));
        assert!(countdown_text(&sample("A4"), 10_000, 10_000).contains(&strings::text(Arg::CountdownShort("P6"))));
        let planned = countdown_text(&sample("A5"), 10_000, 10_000);
        assert!(planned.contains(&strings::text(Arg::WhyAccountMoved { from: "P6", to: "P9" })), "{planned:?}");
    }
}
