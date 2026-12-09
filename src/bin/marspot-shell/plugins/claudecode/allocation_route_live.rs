//! The routing table's live side: whether the ladder has it place live
//! work, the pick it hands the caller, and the placements the caller
//! acted on, kept for the ladder's rollbacks and written to
//! `alloc_events` as a `routed` fact.

use std::path::Path;

use super::super::allocation_adapter::class_word;
use super::super::allocation_events::{Event, EventLog};
use super::{NOTED_CAP, ROUTE, acct_word};
use crate::plugins::allocation::Class;

/// The event kind of a live placement the caller acted on.
pub(in crate::plugins) const ROUTED: &str = "routed";

/// Who acts on a pick and how, for its `routed` fact: the event log's
/// directory, what is placed (`helper`, `refused`, `badge`), the pane
/// (0 for a helper, which has none yet), its class, the account today's
/// rule chose, and what the caller does on the account picked (`start`,
/// `move`).
pub(in crate::plugins) struct Caller<'a> {
    pub dir: &'a Path,
    pub kind: &'static str,
    pub sid: u64,
    pub class: Class,
    pub today: Option<u8>,
    pub did: &'static str,
}

/// What the table says of a placement: the account, whether it is at
/// its last percent for the class while another had room
/// (`Placed::last`), and whether no account had room for it
/// (`Placed::short`), which the caller passes on to `used` as they are;
/// `seq` is its placement line's `seq=`, for the `routed` fact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::plugins) enum Pick {
    None,
    To { to: u8, last: bool, short: bool, seq: u64 },
}

impl Pick {
    pub(super) fn numbered(self, seq: u64) -> Pick {
        match self {
            Pick::To { to, last, short, .. } => Pick::To { to, last, short, seq },
            Pick::None => Pick::None,
        }
    }

    /// The account picked, when `ok` lets the caller act on it: then the
    /// placement is noted as used at `now` and written as `by`'s
    /// `routed` fact.
    pub(in crate::plugins) fn used_if(self, ok: impl Fn(u8) -> bool, now: i64, by: &Caller) -> Option<u8> {
        let Pick::To { to, last, short, seq } = self else { return None };
        if !ok(to) {
            return None;
        }
        used(to, last, short, now);
        record(by, to, last, short, seq, now);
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

/// `<at> claude <sid> routed <to> <class> for=<kind> today=P<n>|-
/// last=0|1 short=0|1 did=<did> seq=<n>`: the one durable record of a
/// live placement, `seq` its placement line's.  `did` says the caller
/// accepted the pick and is about to start or move there, not that the
/// start or move completed: a badge click's `switch_by_hand` may still
/// fail afterwards.
fn record(by: &Caller, to: u8, last: bool, short: bool, seq: u64, now: i64) {
    let detail = format!("for={} today={} last={} short={} did={} seq={seq}", by.kind, acct_word(by.today), u8::from(last), u8::from(short), by.did);
    let ev = Event { at: now, sid: by.sid, kind: ROUTED.into(), profile: Some(to), class: class_word(by.class).into(), detail };
    if let Err(e) = EventLog::new(by.dir.to_path_buf()).append(&ev) {
        marspot::lx_warn!("alloc.events_failed", &format!("{ROUTED} P{to}: {e}"));
    }
}

/// Live placements made at an account's last percent while another had
/// room, since the last call: when each was made.
pub(in crate::plugins) fn take_placed_last() -> Vec<i64> {
    ROUTE.update(|r| std::mem::take(&mut r.lasts))
}
