//! What the shell's main thread reads when it carries a scan's decisions
//! out (`drive::sweep::Desk`), built from the run's state: the feed's
//! rows as the shell's usage feed gives them (the week and Fable read,
//! when each renews; no five-hour window), each account's room, each
//! pane's facts as its last boundary row and its replies say.
//!
//! What the run cannot know is taken as the shell takes it when nothing
//! is known: no move on its way (a move lands at once here), the
//! machine's load not read.  A pane's share of its account's replies is
//! its measured speed's share.

use marspot_term::id_hash::IdMap;
use std::collections::BTreeMap;
use std::time::Duration;

use super::obs::{Feed, Seen, window_panes};
use super::state::State;
use crate::quota::room::Room;
use crate::sched::drive::burn::{Cap, Usage};
use crate::sched::drive::gate::Pane as Facts;
use crate::sched::drive::sweep::{Desk, DeskPane};

/// An account's address as the desk names it.
fn mail(id: u8) -> String {
    format!("P{id}")
}

/// The feed's rows, unix seconds.
pub fn usages(feed: &Feed, origin: i64) -> Vec<Usage> {
    let at = origin + feed.at;
    let renews = |h: f64| at + (h * 3600.0).round() as i64;
    feed.quants
        .iter()
        .map(|q| Usage {
            email: mail(q.id),
            util_5h: None,
            util_7d: Some((1.0 - q.r).clamp(0.0, 1.0)),
            reset_5h: None,
            reset_7d: Some(renews(q.t)),
            caps: vec![Cap { label: "Fable".into(), util: Some((1.0 - q.f / feed.kappa()).clamp(0.0, 1.0)), reset: Some(renews(q.tf)) }],
            collected_at: at,
            limits_as_of: None,
            as_of_5h: None,
            as_of_7d: None,
        })
        .collect()
}

/// Each account's room, as the shell's rooms read the same rows.
fn rooms(feed: &Feed, rows: &[Usage]) -> Vec<(u8, Room)> {
    feed.quants
        .iter()
        .zip(rows)
        .map(|(q, u)| {
            let models = u.caps.iter().map(|c| (c.label.to_ascii_lowercase(), c.util)).collect();
            let status = if q.open { "allowed" } else { "rejected" }.to_string();
            (q.id, Room::Known { status, util_5h: None, util_7d: u.util_7d, reset_7d: u.reset_7d.unwrap_or(i64::MAX), models, models_measured_at: u.collected_at, measured_at: u.collected_at })
        })
        .collect()
}

/// Each pane's boundary rows (`Script::desks`).
pub type Desks = BTreeMap<u64, Vec<(i64, [bool; 4])>>;

/// The pane's last boundary row at `now`: `[child, timer, helpers, focus]`.
fn desk_of(s: &Desks, sid: u64, now: i64) -> [bool; 4] {
    // before any row nothing is known to hold it
    s.get(&sid).and_then(|v| v.iter().rev().find(|(t, _)| *t <= now)).map_or([false; 4], |x| x.1)
}

/// The desk at `now`, by the scene's order (`obs::scene`).
pub fn desk(st: &State, s: &Desks, seen: &Seen, now: i64) -> Desk {
    let secs = |t: i64| Duration::from_secs((now - t).max(0) as u64);
    let panes = window_panes(st)
        .map(|k| {
            let p = &st.panes[k];
            let [child, timer, helpers, focus] = desk_of(s, p.sid, now);
            let facts = Facts {
                awaiting_user: p.resting,
                user_here: focus,
                work_in_flight: child,
                own_timer: timer,
                idle_for: secs(p.last_reply.or(p.bound_at).unwrap_or(now)),
                since_last: p.rebalanced_at.map(secs),
                move_in_flight: false,
                host_load: None,
                helper_bound: helpers,
            };
            let model = Some(if p.fable_main { "fable" } else { "opus" }.to_string());
            DeskPane { facts, resting: p.resting, model }
        })
        .collect();
    let rows = usages(&seen.feed, seen.origin);
    let rooms = rooms(&seen.feed, &rows);
    let profiles = seen.feed.quants.iter().map(|q| (q.id, Some(mail(q.id)))).collect();
    let tokens: IdMap<u64, f64> = window_panes(st).map(|k| (st.panes[k].sid, st.panes[k].speed.0 + st.panes[k].speed.1)).collect();
    let at = seen.origin + now;
    Desk { panes, speeds: seen.trends.speeds(at), feed: rows, rooms, profiles, tokens, now: at, busy: f64::INFINITY, dry: false, waste: true }
}

/// The next moment after `now` a live pane's boundary rows change.
pub fn next_change(st: &State, s: &Desks, now: i64) -> Option<i64> {
    window_panes(st).filter_map(|k| s.get(&st.panes[k].sid)?.iter().map(|x| x.0).find(|t| *t > now)).min()
}
