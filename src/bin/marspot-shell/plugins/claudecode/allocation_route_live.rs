//! The routing table's live side: whether the ladder has it place live
//! work, the pick it hands the caller, and the placements the caller
//! acted on, kept for the ladder's rollbacks.

use super::{NOTED_CAP, ROUTE};

/// What the table says of a placement: the account, whether it is at
/// its last percent for the class while another had room
/// (`Placed::last`), and whether no account had room for it
/// (`Placed::short`), which the caller passes on to `used` as they are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::plugins) enum Pick {
    None,
    To { to: u8, last: bool, short: bool },
}

impl Pick {
    /// The account picked, when `ok` lets the caller act on it: then the
    /// placement is noted as used at `now`.
    pub(in crate::plugins) fn used_if(self, ok: impl Fn(u8) -> bool, now: i64) -> Option<u8> {
        let Pick::To { to, last, short } = self else { return None };
        if !ok(to) {
            return None;
        }
        used(to, last, short, now);
        Some(to)
    }
}

/// The ladder's say on whether the table places live work.
pub(in crate::plugins) fn set_live(on: bool) {
    ROUTE.update(|r| r.live = on);
}

fn live() -> bool {
    ROUTE.get().is_some_and(|r| r.live)
}

/// The live placements of the last hour: when, the account, and
/// whether it was placed short.
pub(in crate::plugins) fn live_placed(now: i64) -> Vec<(i64, u8, bool)> {
    ROUTE.update(|r| {
        r.live_placed.retain(|(at, _, _)| now - at < 3600);
        r.live_placed.clone()
    })
}

/// The table's pick, when the table is live.  The caller still filters
/// it, so it is not kept here; see `used`.
pub(super) fn live_pick(p: Pick) -> Pick {
    if live() { p } else { Pick::None }
}

/// A live placement on `to` the caller acted on, `last` and `short` as
/// its pick said: kept for the ladder's check of refusals after it, and
/// of placements at the last percent.  A pick the caller filtered out
/// placed nothing and is not counted.
fn used(to: u8, last: bool, short: bool, now: i64) {
    ROUTE.update(|r| {
        if r.live_placed.len() >= NOTED_CAP {
            r.live_placed.remove(0);
        }
        r.live_placed.push((now, to, short));
        if last {
            if r.lasts.len() >= NOTED_CAP {
                r.lasts.remove(0);
            }
            r.lasts.push(now);
        }
    });
}

/// Live placements made at an account's last percent while another had
/// room, since the last call: when each was made.
pub(in crate::plugins) fn take_placed_last() -> Vec<i64> {
    ROUTE.update(|r| std::mem::take(&mut r.lasts))
}
